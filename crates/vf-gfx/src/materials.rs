//! 材质配方（原 `material_build.rs`）：类别基色、`MatKey` → 全参数材质、类别 → key。
//!
//! 迁出：`StandardMaterial` 换成 `MatParams`（一一对应的字段名，单位不变：
//! 颜色是 sRGB 分量 0..1、自发光是线性 HDR、角度量是弧度制的粗糙度/清漆）。
//! 纹理句柄换成**标记位**（`rock_normal` 等），因为"有没有挂图"是配方的一部分，
//! "图从哪来"是引擎的事。

use voxel_core::module::Category;

/// 类别基色（沿用 geom::cat_color 的配色语言，避免画风突变）
pub fn cat_base(cat: Category) -> [f32; 3] {
    match cat {
        Category::Structure => [0.55, 0.62, 0.72],
        Category::Cab => [0.82, 0.52, 0.30],
        Category::Wheel => [0.20, 0.20, 0.22],
        Category::Engine => [0.75, 0.40, 0.20],
        Category::Weapon => [0.78, 0.32, 0.28],
        Category::FuelTank => [0.72, 0.66, 0.30],
        Category::Light => [0.92, 0.90, 0.70],
    }
}

/// 视差参数（原 `depth_map` + `parallax_depth_scale` + `ParallaxMappingMethod::Relief`）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParallaxSpec {
    pub depth_scale: f32,
    pub max_steps: u32,
    pub max_layers: f32,
}

/// 一套材质参数。字段名与原 `StandardMaterial` 对齐，便于逐字段对账。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MatParams {
    /// 基色（sRGB 分量）
    pub base_color: [f32; 3],
    /// 不透明度（`alpha_blend` 时才生效）
    pub alpha: f32,
    pub metallic: f32,
    pub perceptual_roughness: f32,
    /// 电介质反射率（Bevy 默认 0.5 = 塑料）
    pub reflectance: f32,
    pub clearcoat: f32,
    pub clearcoat_perceptual_roughness: f32,
    /// 自发光（线性 HDR，>1 才会被 Bloom 咬）
    pub emissive: [f32; 3],
    pub emissive_exposure_weight: f32,
    pub unlit: bool,
    /// true = AlphaMode::Blend；false = Opaque
    pub alpha_blend: bool,
    pub double_sided: bool,
    /// true = 剔除背面（原 `cull_mode: Some(Back)`）；false = 不剔除
    pub backface_culled: bool,
    pub anisotropy_strength: f32,
    pub parallax: Option<ParallaxSpec>,
    /// 地形 UV 重复次数（原 `Affine2::from_scale`）
    pub uv_repeat: Option<f32>,
    /// 是否挂岩石法线/深度图（地形专用）
    pub rock_maps: bool,
    /// 是否挂水面法线图
    pub water_normal: bool,
    /// 屏幕空间透射（水/玻璃）
    pub specular_transmission: f32,
    pub thickness: f32,
    pub ior: f32,
    pub attenuation_distance: f32,
    pub attenuation_color: [f32; 3],
}

impl Default for MatParams {
    fn default() -> Self {
        Self {
            base_color: [1.0, 1.0, 1.0],
            alpha: 1.0,
            metallic: 0.0,
            perceptual_roughness: 0.5,
            reflectance: 0.5,
            clearcoat: 0.0,
            clearcoat_perceptual_roughness: 0.0,
            emissive: [0.0; 3],
            emissive_exposure_weight: 1.0,
            unlit: false,
            alpha_blend: false,
            double_sided: false,
            backface_culled: true,
            anisotropy_strength: 0.0,
            parallax: None,
            uv_repeat: None,
            rock_maps: false,
            water_normal: false,
            specular_transmission: 0.0,
            thickness: 0.0,
            ior: 1.5,
            attenuation_distance: 0.0,
            attenuation_color: [1.0, 1.0, 1.0],
        }
    }
}

/// 材质 key（原 `MatKey`；`Highlight` / `Ghost` / `GridFrame` 带参数）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MatKey {
    Terrain,
    Cab,
    Structure,
    Engine,
    Wheel,
    Weapon,
    FuelTank,
    Light,
    Water,
    Damaged,
    Highlight(bool),
    Ghost(Category),
    GridFrame(bool),
}

/// 材质工厂：把画面顶上去的主战场——全参数都在这里。
pub fn build_material(key: MatKey) -> MatParams {
    match key {
        // 地形：程序化法线 + 视差 + 顶点色过渡冷暖（顶点色由网格侧写，
        // base_color 必须留白）
        MatKey::Terrain => MatParams {
            base_color: [1.0, 1.0, 1.0],
            perceptual_roughness: 0.92,
            metallic: 0.0,
            // 石头/土不是塑料：默认 0.5 的 reflectance 会让地表发"塑料光"
            reflectance: 0.28,
            rock_maps: true,
            // 视差给地表一点厚度感；Relief 比 Occlusion 更不容易出锯齿
            parallax: Some(ParallaxSpec {
                depth_scale: 0.06,
                max_steps: 8,
                max_layers: 8.0,
            }),
            // 地形 UV 是 0..1 铺满 60m：不缩放的话一张 256px 法线图会被拉成
            // 4 texel/m，等于没有细节。30 倍 → 约 2m 一格贴图。
            uv_repeat: Some(30.0),
            ..MatParams::default()
        },
        // 车漆：清漆层是"一眼高级"的关键——底层金属色 + 顶层镜面清漆
        MatKey::Cab => MatParams {
            base_color: cat_base(Category::Cab),
            metallic: 0.5,
            perceptual_roughness: 0.5,
            reflectance: 0.5,
            clearcoat: 1.0,
            clearcoat_perceptual_roughness: 0.3,
            ..MatParams::default()
        },
        // 结构件：拉丝金属观感靠粗糙度+中等金属度（各向异性已禁，见测试）
        // 2 万 lux 太阳下，平面 + 低粗糙度会在镜面角整面过曝成白板
        MatKey::Structure => MatParams {
            base_color: cat_base(Category::Structure),
            metallic: 0.55,
            perceptual_roughness: 0.55,
            reflectance: 0.5,
            ..MatParams::default()
        },
        MatKey::Engine => MatParams {
            base_color: cat_base(Category::Engine),
            metallic: 0.6,
            perceptual_roughness: 0.55,
            reflectance: 0.5,
            ..MatParams::default()
        },
        // 橡胶：完全不导电、极粗糙、几乎不吃反射
        MatKey::Wheel => MatParams {
            base_color: cat_base(Category::Wheel),
            metallic: 0.0,
            perceptual_roughness: 0.85,
            reflectance: 0.35,
            clearcoat: 0.25,
            clearcoat_perceptual_roughness: 0.55,
            ..MatParams::default()
        },
        MatKey::Weapon => MatParams {
            base_color: cat_base(Category::Weapon),
            metallic: 0.6,
            perceptual_roughness: 0.5,
            reflectance: 0.5,
            // 09-04 实机破案：anisotropy 0.45 时南向镜面角整面 10 倍爆亮成
            // 白板 + 巨型 bloom 晕（"白 U"案真凶）。金属材质一律 0。
            anisotropy_strength: 0.0,
            ..MatParams::default()
        },
        MatKey::FuelTank => MatParams {
            base_color: cat_base(Category::FuelTank),
            metallic: 0.45,
            perceptual_roughness: 0.5,
            reflectance: 0.5,
            clearcoat: 0.4,
            clearcoat_perceptual_roughness: 0.35,
            ..MatParams::default()
        },
        // 灯具：HDR 自发光（>1.0）配合 Bloom 出真辉光，不是"亮色块"
        MatKey::Light => MatParams {
            base_color: [0.10, 0.10, 0.10],
            emissive: [6.0, 5.2, 2.6],
            emissive_exposure_weight: 1.0,
            metallic: 0.0,
            perceptual_roughness: 0.3,
            reflectance: 0.5,
            ..MatParams::default()
        },
        // 水面：物理正确的深度吸收。specular_transmission 走屏幕空间透射
        // （能看到水下的地形），thickness + attenuation 让越深越绿。
        MatKey::Water => MatParams {
            base_color: [0.86, 0.94, 0.96],
            metallic: 0.0,
            // 粗糙度由水面"呼吸"动画每帧微调，这里给基准值
            perceptual_roughness: 0.055,
            reflectance: 0.5,
            specular_transmission: 0.98,
            // 厚度必须 > 0 否则透射不生效；attenuation_distance 越小水越"浓"
            thickness: 2.4,
            ior: 1.333,
            attenuation_distance: 1.6,
            attenuation_color: [0.16, 0.62, 0.58],
            water_normal: true,
            // 清漆层：给正午的太阳做一条锐利的高光带，Bloom 会把它拉成光斑。
            // 物理上水没有清漆，这是纯艺术手段。
            clearcoat: 1.0,
            clearcoat_perceptual_roughness: 0.03,
            // 水面从水下也要看得见（仰视水面），所以双面渲染
            double_sided: true,
            backface_culled: false,
            ..MatParams::default()
        },
        // 损伤模块：碳化黑 + 微红自发光——被烧灼过的金属观感；
        // Bloom 把微弱红光拉成"还在冒热"的暗示
        MatKey::Damaged => MatParams {
            base_color: [0.10, 0.09, 0.09],
            metallic: 0.35,
            perceptual_roughness: 0.92,
            emissive: [0.28, 0.05, 0.03],
            ..MatParams::default()
        },
        // 吸附高亮：HDR 自发光，Bloom 让它在任何背景下都跳出来
        MatKey::Highlight(ok) => MatParams {
            base_color: if ok {
                [0.12, 0.42, 0.62]
            } else {
                [0.55, 0.10, 0.08]
            },
            emissive: if ok {
                [0.35, 2.6, 4.2]
            } else {
                [3.6, 0.35, 0.2]
            },
            emissive_exposure_weight: 1.0,
            alpha_blend: true,
            metallic: 0.0,
            perceptual_roughness: 0.5,
            ..MatParams::default()
        },
        // 放置预览：半透明幽灵，保留类别色以便玩家辨认在放什么
        MatKey::Ghost(cat) => {
            let c = cat_base(cat);
            MatParams {
                base_color: c,
                alpha: 0.72,
                emissive: [c[0] * 0.35, c[1] * 0.35, c[2] * 0.35],
                alpha_blend: true,
                metallic: 0.3,
                perceptual_roughness: 0.45,
                clearcoat: 0.6,
                clearcoat_perceptual_roughness: 0.25,
                ..MatParams::default()
            }
        }
        // 预览外框：unlit（不受光照影响，任何时候都清晰），亮度略超 1
        // 让 Bloom 咬一点点边——细线太亮会糊成一团光。
        MatKey::GridFrame(ok) => MatParams {
            base_color: if ok {
                [1.35, 1.35, 1.40]
            } else {
                [1.40, 0.28, 0.26]
            },
            unlit: true,
            alpha_blend: true,
            ..MatParams::default()
        },
    }
}

/// 类别 → 材质 key（建模块实体时用）
pub fn key_for_category(cat: Category) -> MatKey {
    match cat {
        Category::Cab => MatKey::Cab,
        Category::Wheel => MatKey::Wheel,
        Category::Engine => MatKey::Engine,
        Category::Weapon => MatKey::Weapon,
        Category::FuelTank => MatKey::FuelTank,
        Category::Light => MatKey::Light,
        Category::Structure => MatKey::Structure,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// 每个类别都要有对应材质，不能落到某个兜底分支上——
    /// 漏一个类别 = 那类模块变成引擎默认的洋红色"缺材质"块
    #[test]
    fn every_category_maps_to_a_material_key() {
        for cat in [
            Category::Structure,
            Category::Cab,
            Category::Wheel,
            Category::Engine,
            Category::Weapon,
            Category::FuelTank,
            Category::Light,
        ] {
            let key = key_for_category(cat);
            assert_ne!(key, MatKey::Terrain, "{cat:?} 落到了地形材质上（match 漏分支）");
        }
        // 车漆和结构件必须是不同材质，否则整车一个质感
        assert_ne!(
            key_for_category(Category::Cab),
            key_for_category(Category::Structure)
        );
    }

    /// 发光件必须用 HDR 强度（>1.0），否则 Bloom 吃不到、只是"亮色块"
    #[test]
    fn emissive_materials_are_hdr() {
        let mats = test_materials();
        let light = &mats[&MatKey::Light];
        assert!(
            light.emissive[0] > 1.0 || light.emissive[1] > 1.0,
            "灯具自发光不是 HDR: {:?}",
            light.emissive
        );
        for ok in [true, false] {
            let h = &mats[&MatKey::Highlight(ok)];
            let peak = h.emissive[0].max(h.emissive[1]).max(h.emissive[2]);
            assert!(peak > 1.0, "高亮材质 {ok} 自发光不是 HDR: {peak}");
            assert!(h.alpha_blend, "高亮需要混合才能透出底色");
        }
    }

    /// 车漆必须有清漆层（车漆感），但清漆不能做成镜面——
    /// 平面 + 低粗糙度清漆在 2 万 lux 太阳镜面角整面过曝成白板（09-04 实机认证），
    /// 光滑上限收在 0.35：保留釉面感，镜面角不再眩光
    #[test]
    fn car_paint_has_clearcoat() {
        let mats = test_materials();
        let cab = &mats[&MatKey::Cab];
        assert!(cab.clearcoat > 0.9, "车漆清漆太弱: {}", cab.clearcoat);
        assert!(
            cab.clearcoat_perceptual_roughness < 0.35,
            "清漆不够光滑: {}",
            cab.clearcoat_perceptual_roughness
        );
        assert!(cab.metallic > 0.4, "车漆底漆应是金属漆");
    }

    /// 09-04 "白 U"案回归门：金属材质一律禁用各向异性。
    /// 重新引入前必须先实机四角度对照验证。
    #[test]
    fn no_anisotropy_on_metallic_materials() {
        let mats = test_materials();
        for key in [
            MatKey::Cab,
            MatKey::Structure,
            MatKey::Engine,
            MatKey::Weapon,
            MatKey::FuelTank,
        ] {
            let m = &mats[&key];
            assert!(
                m.anisotropy_strength.abs() < 1e-6,
                "{key:?} 金属材质带各向异性 {}: 镜面角会爆亮（09-04 白 U 案）",
                m.anisotropy_strength
            );
        }
    }

    /// 水面必须是物理透射路径：透射 + 厚度 + 衰减色 + 水的折射率。
    /// 缺任何一项都会退回"半透明蓝塑料片"。
    #[test]
    fn water_uses_physical_transmission() {
        let mats = test_materials();
        let w = &mats[&MatKey::Water];
        assert!(w.specular_transmission > 0.9, "透射太弱");
        assert!(w.thickness > 0.0, "厚度为 0 时透射不生效");
        assert!((w.ior - 1.333).abs() < 1e-3, "折射率不是水: {}", w.ior);
        assert!(w.attenuation_distance > 0.0, "没有衰减距离 = 水不会越深越绿");
        assert!(w.water_normal, "水面缺法线贴图");
        assert!(w.clearcoat > 0.5, "水面缺清漆，正午没有高光带");
        // 水面从水下要能看到（仰视）
        assert!(!w.backface_culled, "水面不能剔除背面");
        assert!(w.double_sided, "水面应双面");
    }

    /// 地形的视差不能太大：超过 0.2 在斜视角会明显"泳动"
    #[test]
    fn parallax_is_conservative() {
        let mats = test_materials();
        let m = &mats[&MatKey::Terrain];
        let p = m.parallax.expect("地形应有视差");
        assert!(
            p.depth_scale > 0.0 && p.depth_scale <= 0.15,
            "Terrain 视差深度不合理: {}",
            p.depth_scale
        );
    }

    /// 非金属材质的 reflectance 必须低于默认 0.5——0.5 是塑料的典型值，
    /// 石头/橡胶套用会让整个场景泛着一层"塑料高光"
    #[test]
    fn dielectric_reflectance_is_lowered() {
        let mats = test_materials();
        for key in [MatKey::Terrain, MatKey::Wheel] {
            let m = &mats[&key];
            assert!(
                m.reflectance < 0.45,
                "{key:?} 的 reflectance {} 仍是塑料默认值",
                m.reflectance
            );
        }
    }

    /// 建一整套材质用于断言（纯函数，不碰引擎资源）
    fn test_materials() -> HashMap<MatKey, MatParams> {
        let mut out = HashMap::new();
        for key in [
            MatKey::Terrain,
            MatKey::Cab,
            MatKey::Structure,
            MatKey::Engine,
            MatKey::Wheel,
            MatKey::Weapon,
            MatKey::FuelTank,
            MatKey::Light,
            MatKey::Water,
            MatKey::Highlight(true),
            MatKey::Highlight(false),
            MatKey::Ghost(Category::Cab),
            MatKey::Ghost(Category::Wheel),
            MatKey::GridFrame(true),
            MatKey::GridFrame(false),
        ] {
            out.insert(key, build_material(key));
        }
        out
    }
}

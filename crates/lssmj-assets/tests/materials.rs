//! PBR 材质：范围校验、夹取、NaN 拒绝、材质库增删改与纹理引用交叉校验。

mod support;

use lssmj_assets::{
    AssetError, ImageAsset, MAX_EMISSIVE_STRENGTH, MAX_IBL_SCALE, MAX_NORMAL_STRENGTH,
    MAX_UV_SCALE, MaterialLibrary, MaterialSpec, TextureId, TextureLibrary,
};

fn assert_non_finite(spec: &MaterialSpec, field: &'static str) {
    match spec.validate() {
        Err(AssetError::NonFiniteField(name)) => assert_eq!(name, field),
        other => panic!("expected NonFiniteField({field}), got {other:?}"),
    }
}

fn assert_out_of_range(spec: &MaterialSpec, field: &'static str) {
    match spec.validate() {
        Err(AssetError::OutOfRangeField { field: name, .. }) => assert_eq!(name, field),
        other => panic!("expected OutOfRangeField({field}), got {other:?}"),
    }
}

#[test]
fn default_material_is_valid() {
    let spec = MaterialSpec::default();
    assert_eq!(spec.base_color, [1.0, 1.0, 1.0, 1.0]);
    assert_eq!(spec.metallic, 0.0);
    assert_eq!(spec.roughness, 0.5);
    assert_eq!(spec.emissive, [0.0, 0.0, 0.0]);
    assert_eq!(spec.emissive_strength, 0.0);
    assert_eq!(spec.base_color_texture, None);
    assert_eq!(spec.uv_scale, 1.0);
    assert_eq!(spec.normal_texture, None);
    assert_eq!(spec.normal_strength, 1.0);
    assert_eq!(spec.alpha, 1.0);
    assert_eq!(spec.ibl_scale, 1.0);
    assert!(!spec.is_transparent());
    spec.validate().expect("default valid");
}

#[test]
fn validate_accepts_boundary_values() {
    let spec = MaterialSpec {
        base_color: [0.0, 0.0, 0.0, 0.0],
        metallic: 1.0,
        roughness: 0.0,
        emissive: [1.0, 0.0, 1.0],
        emissive_strength: MAX_EMISSIVE_STRENGTH,
        base_color_texture: Some(TextureId(1)),
        uv_scale: MAX_UV_SCALE,
        normal_texture: Some(TextureId(2)),
        normal_strength: MAX_NORMAL_STRENGTH,
        alpha: 0.0,
        ibl_scale: MAX_IBL_SCALE,
    };
    spec.validate().expect("boundaries valid");
    assert!(spec.is_transparent());

    let tiny_uv = MaterialSpec {
        uv_scale: 1.0e-6,
        ..MaterialSpec::default()
    };
    tiny_uv.validate().expect("positive uv valid");
}

#[test]
fn validate_rejects_non_finite_fields() {
    assert_non_finite(
        &MaterialSpec {
            base_color: [f32::NAN, 0.0, 0.0, 1.0],
            ..MaterialSpec::default()
        },
        "base_color",
    );
    assert_non_finite(
        &MaterialSpec {
            metallic: f32::INFINITY,
            ..MaterialSpec::default()
        },
        "metallic",
    );
    assert_non_finite(
        &MaterialSpec {
            roughness: f32::NEG_INFINITY,
            ..MaterialSpec::default()
        },
        "roughness",
    );
    assert_non_finite(
        &MaterialSpec {
            emissive: [0.0, f32::NAN, 0.0],
            ..MaterialSpec::default()
        },
        "emissive",
    );
    assert_non_finite(
        &MaterialSpec {
            emissive_strength: f32::NAN,
            ..MaterialSpec::default()
        },
        "emissive_strength",
    );
    assert_non_finite(
        &MaterialSpec {
            uv_scale: f32::INFINITY,
            ..MaterialSpec::default()
        },
        "uv_scale",
    );
    assert_non_finite(
        &MaterialSpec {
            normal_strength: f32::NAN,
            ..MaterialSpec::default()
        },
        "normal_strength",
    );
    assert_non_finite(
        &MaterialSpec {
            alpha: f32::INFINITY,
            ..MaterialSpec::default()
        },
        "alpha",
    );
    assert_non_finite(
        &MaterialSpec {
            ibl_scale: f32::NEG_INFINITY,
            ..MaterialSpec::default()
        },
        "ibl_scale",
    );
}

#[test]
fn validate_rejects_out_of_range_fields() {
    assert_out_of_range(
        &MaterialSpec {
            base_color: [1.5, 0.0, 0.0, 1.0],
            ..MaterialSpec::default()
        },
        "base_color",
    );
    assert_out_of_range(
        &MaterialSpec {
            base_color: [0.0, 0.0, 0.0, -0.1],
            ..MaterialSpec::default()
        },
        "base_color",
    );
    assert_out_of_range(
        &MaterialSpec {
            metallic: -0.1,
            ..MaterialSpec::default()
        },
        "metallic",
    );
    assert_out_of_range(
        &MaterialSpec {
            roughness: 1.1,
            ..MaterialSpec::default()
        },
        "roughness",
    );
    assert_out_of_range(
        &MaterialSpec {
            emissive: [0.0, -0.2, 0.0],
            ..MaterialSpec::default()
        },
        "emissive",
    );
    assert_out_of_range(
        &MaterialSpec {
            emissive_strength: -1.0,
            ..MaterialSpec::default()
        },
        "emissive_strength",
    );
    assert_out_of_range(
        &MaterialSpec {
            emissive_strength: MAX_EMISSIVE_STRENGTH + 1.0,
            ..MaterialSpec::default()
        },
        "emissive_strength",
    );
    assert_out_of_range(
        &MaterialSpec {
            uv_scale: 0.0,
            ..MaterialSpec::default()
        },
        "uv_scale",
    );
    assert_out_of_range(
        &MaterialSpec {
            uv_scale: -2.0,
            ..MaterialSpec::default()
        },
        "uv_scale",
    );
    assert_out_of_range(
        &MaterialSpec {
            uv_scale: MAX_UV_SCALE + 1.0,
            ..MaterialSpec::default()
        },
        "uv_scale",
    );
    assert_out_of_range(
        &MaterialSpec {
            normal_strength: -0.1,
            ..MaterialSpec::default()
        },
        "normal_strength",
    );
    assert_out_of_range(
        &MaterialSpec {
            normal_strength: MAX_NORMAL_STRENGTH + 0.1,
            ..MaterialSpec::default()
        },
        "normal_strength",
    );
    assert_out_of_range(
        &MaterialSpec {
            alpha: -0.01,
            ..MaterialSpec::default()
        },
        "alpha",
    );
    assert_out_of_range(
        &MaterialSpec {
            alpha: 1.01,
            ..MaterialSpec::default()
        },
        "alpha",
    );
    assert_out_of_range(
        &MaterialSpec {
            ibl_scale: -0.1,
            ..MaterialSpec::default()
        },
        "ibl_scale",
    );
    assert_out_of_range(
        &MaterialSpec {
            ibl_scale: MAX_IBL_SCALE + 0.1,
            ..MaterialSpec::default()
        },
        "ibl_scale",
    );
}

#[test]
fn clamped_fixes_finite_out_of_range_values() {
    let spec = MaterialSpec {
        base_color: [-1.0, 2.0, 0.5, 1.5],
        metallic: -2.0,
        roughness: 3.0,
        emissive: [-0.5, 2.0, 0.25],
        emissive_strength: 1.0e9,
        base_color_texture: Some(TextureId(3)),
        uv_scale: 1.0e9,
        normal_texture: Some(TextureId(4)),
        normal_strength: 9.0,
        alpha: 3.0,
        ibl_scale: -2.0,
    };
    let clamped = spec.clamped().expect("finite input clamps");
    assert_eq!(clamped.base_color, [0.0, 1.0, 0.5, 1.0]);
    assert_eq!(clamped.metallic, 0.0);
    assert_eq!(clamped.roughness, 1.0);
    assert_eq!(clamped.emissive, [0.0, 1.0, 0.25]);
    assert_eq!(clamped.emissive_strength, MAX_EMISSIVE_STRENGTH);
    assert_eq!(clamped.base_color_texture, Some(TextureId(3)));
    assert_eq!(clamped.uv_scale, MAX_UV_SCALE);
    assert_eq!(clamped.normal_texture, Some(TextureId(4)));
    assert_eq!(clamped.normal_strength, MAX_NORMAL_STRENGTH);
    assert_eq!(clamped.alpha, 1.0);
    assert_eq!(clamped.ibl_scale, 0.0);
    clamped.validate().expect("clamped is valid");
}

#[test]
fn clamped_uv_scale_non_positive_becomes_identity() {
    for uv in [0.0, -0.5] {
        let spec = MaterialSpec {
            uv_scale: uv,
            ..MaterialSpec::default()
        };
        let clamped = spec.clamped().expect("finite");
        assert_eq!(clamped.uv_scale, 1.0);
    }
}

#[test]
fn clamped_rejects_non_finite_values() {
    let spec = MaterialSpec {
        roughness: f32::NAN,
        ..MaterialSpec::default()
    };
    assert_eq!(
        spec.clamped().expect_err("nan"),
        AssetError::NonFiniteField("roughness")
    );
    let spec = MaterialSpec {
        base_color: [0.0, f32::INFINITY, 0.0, 1.0],
        ..MaterialSpec::default()
    };
    assert_eq!(
        spec.clamped().expect_err("inf"),
        AssetError::NonFiniteField("base_color")
    );
}

#[test]
fn material_library_insert_get_and_duplicate_error() {
    let mut library = MaterialLibrary::new();
    assert!(library.is_empty());

    let spec = MaterialSpec {
        base_color: [0.25, 0.5, 0.75, 1.0],
        roughness: 0.3,
        ..MaterialSpec::default()
    };
    library.insert(42, spec).expect("insert");
    assert_eq!(library.len(), 1);
    assert_eq!(library.get(42), Some(&spec));
    assert_eq!(library.get(43), None);

    assert_eq!(
        library
            .insert(42, MaterialSpec::default())
            .expect_err("dup"),
        AssetError::MaterialExists(42)
    );
    assert_eq!(library.len(), 1);
    assert_eq!(library.get(42), Some(&spec), "duplicate must not overwrite");
}

#[test]
fn material_library_upsert_replaces() {
    let mut library = MaterialLibrary::new();
    let first = MaterialSpec::default();
    let second = MaterialSpec {
        metallic: 1.0,
        roughness: 0.1,
        ..MaterialSpec::default()
    };

    assert_eq!(library.upsert(7, first).expect("upsert new"), None);
    assert_eq!(library.len(), 1);
    assert_eq!(
        library.upsert(7, second).expect("upsert replace"),
        Some(first)
    );
    assert_eq!(library.len(), 1);
    assert_eq!(library.get(7), Some(&second));
}

#[test]
fn material_library_capacity_limit() {
    let mut library = MaterialLibrary::with_capacity(2);
    assert_eq!(library.max_materials(), 2);
    library.insert(1, MaterialSpec::default()).expect("first");
    library.insert(2, MaterialSpec::default()).expect("second");

    assert_eq!(
        library
            .insert(3, MaterialSpec::default())
            .expect_err("full"),
        AssetError::MaterialCountLimit { max: 2 }
    );
    assert_eq!(
        library
            .upsert(3, MaterialSpec::default())
            .expect_err("upsert full"),
        AssetError::MaterialCountLimit { max: 2 }
    );
    // 替换已有 ID 不占新容量。
    library
        .upsert(
            2,
            MaterialSpec {
                metallic: 0.5,
                ..MaterialSpec::default()
            },
        )
        .expect("replace at capacity");
    assert_eq!(library.len(), 2);
}

#[test]
fn material_library_insert_rejects_invalid_spec() {
    let mut library = MaterialLibrary::new();
    let invalid = MaterialSpec {
        metallic: f32::NAN,
        ..MaterialSpec::default()
    };
    assert_eq!(
        library.insert(1, invalid).expect_err("invalid"),
        AssetError::NonFiniteField("metallic")
    );
    assert!(library.is_empty());
}

#[test]
fn material_library_remove_and_default_material() {
    let mut library = MaterialLibrary::new();
    assert_eq!(library.default_material(), &MaterialSpec::default());

    let custom_default = MaterialSpec {
        base_color: [0.5, 0.5, 0.5, 1.0],
        ..MaterialSpec::default()
    };
    library
        .set_default_material(custom_default)
        .expect("set default");
    assert_eq!(library.default_material(), &custom_default);

    library.insert(11, MaterialSpec::default()).expect("insert");
    assert_eq!(library.remove(11), Some(MaterialSpec::default()));
    assert_eq!(library.remove(11), None);
    assert!(library.is_empty());

    assert_eq!(
        library
            .set_default_material(MaterialSpec {
                roughness: -1.0,
                ..MaterialSpec::default()
            })
            .expect_err("invalid default"),
        AssetError::OutOfRangeField {
            field: "roughness",
            value: -1.0,
            min: 0.0,
            max: 1.0,
        }
    );
    assert_eq!(library.default_material(), &custom_default);
}

#[test]
fn material_library_iter_visits_all_entries() {
    let mut library = MaterialLibrary::new();
    library.insert(1, MaterialSpec::default()).expect("a");
    library.insert(2, MaterialSpec::default()).expect("b");

    let mut ids: Vec<u64> = library.iter().map(|(asset_id, _)| asset_id).collect();
    ids.sort_unstable();
    assert_eq!(ids, vec![1, 2]);
}

#[test]
fn validate_textures_reports_missing_reference() {
    let mut materials = MaterialLibrary::new();
    let spec = MaterialSpec {
        base_color_texture: Some(TextureId(5)),
        ..MaterialSpec::default()
    };
    materials
        .insert(77, spec)
        .expect("insert with pending texture");

    let mut textures = TextureLibrary::new();
    assert_eq!(
        materials.validate_textures(&textures).expect_err("missing"),
        AssetError::MissingTexture {
            asset_id: 77,
            texture: TextureId(5),
        }
    );

    textures
        .insert(
            TextureId(5),
            ImageAsset::new_rgba(1, 1, vec![0, 0, 0, 255]).unwrap(),
        )
        .expect("texture");
    materials.validate_textures(&textures).expect("resolved");
}

#[test]
fn validate_textures_ignores_untextured_materials() {
    let mut materials = MaterialLibrary::new();
    materials.insert(1, MaterialSpec::default()).expect("plain");
    materials
        .validate_textures(&TextureLibrary::new())
        .expect("no references");
}

#[test]
fn normal_texture_reference_is_cross_checked_and_alpha_marks_transparency() {
    let mut materials = MaterialLibrary::new();
    let spec = MaterialSpec {
        base_color_texture: Some(TextureId(1)),
        normal_texture: Some(TextureId(2)),
        normal_strength: 2.0,
        alpha: 0.5,
        ibl_scale: 0.75,
        ..MaterialSpec::default()
    };
    assert!(spec.is_transparent());
    materials.insert(9, spec).expect("insert");

    let mut textures = TextureLibrary::new();
    textures
        .insert(
            TextureId(1),
            ImageAsset::new_rgba(1, 1, vec![255; 4]).unwrap(),
        )
        .unwrap();
    assert_eq!(
        materials
            .validate_textures(&textures)
            .expect_err("normal missing"),
        AssetError::MissingTexture {
            asset_id: 9,
            texture: TextureId(2),
        }
    );
    textures
        .insert(
            TextureId(2),
            ImageAsset::new_rgba(1, 1, vec![128, 128, 255, 255]).unwrap(),
        )
        .unwrap();
    materials
        .validate_textures(&textures)
        .expect("both resolved");
}

#[test]
fn full_opacity_is_not_transparent() {
    let spec = MaterialSpec {
        alpha: 1.0,
        ..MaterialSpec::default()
    };
    assert!(!spec.is_transparent());
    let fractional = MaterialSpec {
        alpha: 0.999,
        ..MaterialSpec::default()
    };
    assert!(fractional.is_transparent());
    let boundary = MaterialSpec {
        alpha: 0.0,
        ..MaterialSpec::default()
    };
    assert!(boundary.is_transparent());
    // A translucent base-colour alpha also marks the material transparent.
    let base_alpha = MaterialSpec {
        base_color: [1.0, 1.0, 1.0, 0.5],
        ..MaterialSpec::default()
    };
    assert!(base_alpha.is_transparent());
}

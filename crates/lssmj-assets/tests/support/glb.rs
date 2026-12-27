//! 测试用最小 glTF 2.0 构造器：把顶点/索引/动画数据写进 BIN，再封装为 GLB 2.0。
#![allow(dead_code)]

use serde_json::{Value, json};

/// glTF 组件类型常量。
pub const F32: u32 = 5126;
pub const U8: u32 = 5121;
pub const U16: u32 = 5123;
pub const U32: u32 = 5125;

/// 构造 glTF JSON + BIN 数据。
#[derive(Clone)]
pub struct GltfBuilder {
    pub json: Value,
    pub bin: Vec<u8>,
}

impl GltfBuilder {
    /// 空文档（含 asset/buffers/bufferViews/accessors/meshes/nodes）。
    pub fn new() -> Self {
        Self {
            json: json!({
                "asset": { "version": "2.0", "generator": "lssmj-assets tests" },
                "buffers": [ { "byteLength": 0 } ],
                "bufferViews": [],
                "accessors": [],
                "meshes": [],
                "nodes": [],
                "skins": [],
                "animations": [],
                "scenes": [],
            }),
            bin: Vec::new(),
        }
    }

    fn align(&mut self) {
        while !self.bin.len().is_multiple_of(4) {
            self.bin.push(0);
        }
    }

    /// 追加一段字节为 bufferView，返回视图索引。
    pub fn add_view(&mut self, data: &[u8], stride: Option<usize>) -> usize {
        self.align();
        let offset = self.bin.len();
        self.bin.extend_from_slice(data);
        let views = self.json["bufferViews"]
            .as_array_mut()
            .expect("bufferViews array");
        let mut view = json!({
            "buffer": 0,
            "byteOffset": offset,
            "byteLength": data.len(),
        });
        if let Some(stride) = stride {
            view["byteStride"] = json!(stride);
        }
        views.push(view);
        views.len() - 1
    }

    /// 追加紧致访问器，返回访问器索引。
    pub fn add_accessor(
        &mut self,
        data: &[u8],
        component_type: u32,
        type_: &str,
        count: usize,
        normalized: bool,
    ) -> usize {
        let view = self.add_view(data, None);
        let accessors = self.json["accessors"]
            .as_array_mut()
            .expect("accessors array");
        let mut accessor = json!({
            "bufferView": view,
            "componentType": component_type,
            "type": type_,
            "count": count,
        });
        if normalized {
            accessor["normalized"] = json!(true);
        }
        accessors.push(accessor);
        accessors.len() - 1
    }

    /// 追加 f32 访问器（`components` 为每个元素的标量数）。
    pub fn add_f32(&mut self, values: &[f32], type_: &str, components: usize) -> usize {
        let mut bytes = Vec::with_capacity(values.len() * 4);
        for value in values {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        self.add_accessor(&bytes, F32, type_, values.len() / components, false)
    }

    /// 追加 `VEC3` f32 访问器。
    pub fn add_vec3_f32(&mut self, values: &[[f32; 3]]) -> usize {
        let flat: Vec<f32> = values.iter().flatten().copied().collect();
        self.add_f32(&flat, "VEC3", 3)
    }

    /// 追加 `POSITION` 访问器（`VEC3` f32，附带 min/max）。
    pub fn add_positions(&mut self, values: &[[f32; 3]]) -> usize {
        let index = self.add_vec3_f32(values);
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for value in values {
            for axis in 0..3 {
                if value[axis] < min[axis] {
                    min[axis] = value[axis];
                }
                if value[axis] > max[axis] {
                    max[axis] = value[axis];
                }
            }
        }
        if values.is_empty() {
            min = [0.0; 3];
            max = [0.0; 3];
        }
        self.json["accessors"][index]["min"] = json!(min);
        self.json["accessors"][index]["max"] = json!(max);
        index
    }

    /// 追加 `VEC2` f32 访问器。
    pub fn add_vec2_f32(&mut self, values: &[[f32; 2]]) -> usize {
        let flat: Vec<f32> = values.iter().flatten().copied().collect();
        self.add_f32(&flat, "VEC2", 2)
    }

    /// 追加 `VEC4` f32 访问器。
    pub fn add_vec4_f32(&mut self, values: &[[f32; 4]]) -> usize {
        let flat: Vec<f32> = values.iter().flatten().copied().collect();
        self.add_f32(&flat, "VEC4", 4)
    }

    /// 追加 `SCALAR` f32 访问器。
    pub fn add_scalar_f32(&mut self, values: &[f32]) -> usize {
        self.add_f32(values, "SCALAR", 1)
    }

    /// 追加 `MAT4` f32 访问器（列主序 16 个浮点）。
    pub fn add_mat4_f32(&mut self, values: &[[f32; 16]]) -> usize {
        let flat: Vec<f32> = values.iter().flatten().copied().collect();
        self.add_f32(&flat, "MAT4", 16)
    }

    /// 追加 u16 索引访问器。
    pub fn add_indices_u16(&mut self, values: &[u16]) -> usize {
        let mut bytes = Vec::with_capacity(values.len() * 2);
        for value in values {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        self.add_accessor(&bytes, U16, "SCALAR", values.len(), false)
    }

    /// 追加 u32 索引访问器。
    pub fn add_indices_u32(&mut self, values: &[u32]) -> usize {
        let mut bytes = Vec::with_capacity(values.len() * 4);
        for value in values {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        self.add_accessor(&bytes, U32, "SCALAR", values.len(), false)
    }

    /// 追加 u8 索引访问器。
    pub fn add_indices_u8(&mut self, values: &[u8]) -> usize {
        self.add_accessor(values, U8, "SCALAR", values.len(), false)
    }

    /// 追加 `VEC4` u8 访问器。
    pub fn add_vec4_u8(&mut self, values: &[[u8; 4]]) -> usize {
        let flat: Vec<u8> = values.iter().flatten().copied().collect();
        self.add_accessor(&flat, U8, "VEC4", values.len(), false)
    }

    /// 追加 `VEC4` u16 访问器。
    pub fn add_vec4_u16(&mut self, values: &[[u16; 4]]) -> usize {
        let mut bytes = Vec::with_capacity(values.len() * 8);
        for value in values {
            for component in value {
                bytes.extend_from_slice(&component.to_le_bytes());
            }
        }
        self.add_accessor(&bytes, U16, "VEC4", values.len(), false)
    }

    /// 向 `json[key]` 数组追加值，返回其索引。
    pub fn push(&mut self, key: &str, value: Value) -> usize {
        let array = self.json[key]
            .as_array_mut()
            .unwrap_or_else(|| panic!("{key} is not an array"));
        array.push(value);
        array.len() - 1
    }

    /// 完成：补齐 BIN 对齐、写回 `buffers[0].byteLength`，返回 (JSON 字节, BIN 字节)。
    pub fn finish_parts(mut self) -> (Vec<u8>, Vec<u8>) {
        self.align();
        self.json["buffers"][0]["byteLength"] = json!(self.bin.len());
        let json_bytes = serde_json::to_vec(&self.json).expect("serialize json");
        (json_bytes, self.bin)
    }

    /// 完成并封装为 GLB 2.0（不消耗 builder，可多次调用）。
    pub fn finish(&self) -> Vec<u8> {
        let (json, bin) = self.clone().finish_parts();
        assemble_glb(&json, Some(&bin))
    }
}

/// 把 JSON 字节与可选 BIN 字节封装为 GLB 2.0 容器（块按 4 字节对齐补齐）。
pub fn assemble_glb(json: &[u8], bin: Option<&[u8]>) -> Vec<u8> {
    let json_padding = (4 - (json.len() % 4)) % 4;
    let json_chunk_len = json.len() + json_padding;
    let bin_padding = bin.map_or(0, |data| (4 - (data.len() % 4)) % 4);
    let bin_chunk_len = bin.map_or(0, |data| data.len() + bin_padding);
    let total = 12 + 8 + json_chunk_len + if bin.is_some() { 8 + bin_chunk_len } else { 0 };

    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_chunk_len as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(json);
    out.extend(std::iter::repeat_n(b' ', json_padding));
    if let Some(bin) = bin {
        out.extend_from_slice(&(bin_chunk_len as u32).to_le_bytes());
        out.extend_from_slice(b"BIN\0");
        out.extend_from_slice(bin);
        out.extend(std::iter::repeat_n(0u8, bin_padding));
    }
    out
}

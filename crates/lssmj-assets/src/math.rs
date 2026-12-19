//! 内部线性代数：列主序 4x4 仿射矩阵、四元数、TRS 组合与矩阵分解。
//!
//! 仅服务于模型加载与蒙皮求值，不对外导出。矩阵采用 glTF 的列主序约定：
//! `cols[col][row]`，平移位于 `cols[3][0..3]`。

/// 三维向量（行向量语义的普通数组）。
pub(crate) type Vec3 = [f32; 3];

/// 四元数，顺序 `(x, y, z, w)`，与 glTF 一致。
pub(crate) type Quat = [f32; 4];

/// 单位四元数。
pub(crate) const QUAT_IDENTITY: Quat = [0.0, 0.0, 0.0, 1.0];

/// 列主序 4x4 仿射矩阵。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Mat4 {
    /// `cols[col][row]`。
    pub(crate) cols: [[f32; 4]; 4],
}

impl Mat4 {
    /// 单位矩阵。
    pub(crate) const IDENTITY: Self = Self {
        cols: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
    };

    /// 由 glTF 列主序 16 个浮点数构造。
    pub(crate) fn from_cols_array(values: [f32; 16]) -> Self {
        let mut cols = [[0.0f32; 4]; 4];
        for (col, out) in cols.iter_mut().enumerate() {
            out.copy_from_slice(&values[col * 4..col * 4 + 4]);
        }
        Self { cols }
    }

    /// 由平移、旋转（单位四元数）、缩放组合 `T * R * S`。
    pub(crate) fn from_trs(translation: Vec3, rotation: Quat, scale: Vec3) -> Self {
        let [x, y, z, w] = rotation;
        let (xx, yy, zz) = (x * x, y * y, z * z);
        let (xy, xz, yz) = (x * y, x * z, y * z);
        let (wx, wy, wz) = (w * x, w * y, w * z);
        // 旋转矩阵（行主序 3x3）。
        let r = [
            [1.0 - 2.0 * (yy + zz), 2.0 * (xy - wz), 2.0 * (xz + wy)],
            [2.0 * (xy + wz), 1.0 - 2.0 * (xx + zz), 2.0 * (yz - wx)],
            [2.0 * (xz - wy), 2.0 * (yz + wx), 1.0 - 2.0 * (xx + yy)],
        ];
        let sx = scale[0];
        let sy = scale[1];
        let sz = scale[2];
        Self {
            cols: [
                [r[0][0] * sx, r[1][0] * sx, r[2][0] * sx, 0.0],
                [r[0][1] * sy, r[1][1] * sy, r[2][1] * sy, 0.0],
                [r[0][2] * sz, r[1][2] * sz, r[2][2] * sz, 0.0],
                [translation[0], translation[1], translation[2], 1.0],
            ],
        }
    }

    /// 矩阵乘法 `self * rhs`。
    pub(crate) fn mul(&self, rhs: &Self) -> Self {
        let mut cols = [[0.0f32; 4]; 4];
        for (col, out) in cols.iter_mut().enumerate() {
            for (row, cell) in out.iter_mut().enumerate() {
                *cell = (0..4)
                    .map(|k| self.cols[k][row] * rhs.cols[col][k])
                    .sum::<f32>();
            }
        }
        Self { cols }
    }

    /// 变换点（仿射，忽略 w 分量）。
    pub(crate) fn transform_point(&self, point: Vec3) -> Vec3 {
        let [px, py, pz] = point;
        let mut out = [0.0f32; 3];
        for (row, cell) in out.iter_mut().enumerate() {
            *cell = self.cols[0][row] * px
                + self.cols[1][row] * py
                + self.cols[2][row] * pz
                + self.cols[3][row];
        }
        out
    }

    /// 用左上 3x3 线性部分变换方向/法线（不归一化）。
    pub(crate) fn transform_direction(&self, direction: Vec3) -> Vec3 {
        let [dx, dy, dz] = direction;
        let mut out = [0.0f32; 3];
        for (row, cell) in out.iter_mut().enumerate() {
            *cell = self.cols[0][row] * dx + self.cols[1][row] * dy + self.cols[2][row] * dz;
        }
        out
    }
}

/// 归一化三维向量；长度过小时返回 `None`。
pub(crate) fn normalize3(value: Vec3) -> Option<Vec3> {
    let length_sq = value[0] * value[0] + value[1] * value[1] + value[2] * value[2];
    if !length_sq.is_finite() || length_sq <= 1.0e-16 {
        return None;
    }
    let inverse = 1.0 / length_sq.sqrt();
    Some([value[0] * inverse, value[1] * inverse, value[2] * inverse])
}

/// 归一化四元数；非有限或长度过小时返回 `None`。
pub(crate) fn normalize_quat(value: Quat) -> Option<Quat> {
    if value.iter().any(|component| !component.is_finite()) {
        return None;
    }
    let length_sq = value
        .iter()
        .map(|component| component * component)
        .sum::<f32>();
    if length_sq <= 1.0e-12 {
        return None;
    }
    let inverse = 1.0 / length_sq.sqrt();
    Some([
        value[0] * inverse,
        value[1] * inverse,
        value[2] * inverse,
        value[3] * inverse,
    ])
}

/// 四元数球面线性插值（最短路径）；`t` 不夹取，调用方保证在 `[0, 1]`。
pub(crate) fn slerp(a: Quat, b: Quat, t: f32) -> Quat {
    let mut dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    let mut end = b;
    if dot < 0.0 {
        dot = -dot;
        end = [-b[0], -b[1], -b[2], -b[3]];
    }
    let result = if dot > 0.9995 {
        let mut out = [0.0f32; 4];
        for i in 0..4 {
            out[i] = a[i] + (end[i] - a[i]) * t;
        }
        out
    } else {
        let theta = dot.clamp(-1.0, 1.0).acos();
        let sin_theta = theta.sin();
        if sin_theta.abs() <= 1.0e-8 {
            a
        } else {
            let w0 = ((1.0 - t) * theta).sin() / sin_theta;
            let w1 = (t * theta).sin() / sin_theta;
            let mut out = [0.0f32; 4];
            for i in 0..4 {
                out[i] = a[i] * w0 + end[i] * w1;
            }
            out
        }
    };
    normalize_quat(result).unwrap_or(QUAT_IDENTITY)
}

/// 将列主序 4x4 仿射矩阵分解为 `(平移, 旋转, 缩放)`。
///
/// 假设矩阵无剪切；负行列式时把负号归到 X 轴缩放。退化（某轴缩放为 0）
/// 时旋转回退为单位四元数。输入含非有限值时返回 `None`。
pub(crate) fn decompose_matrix(values: [f32; 16]) -> Option<(Vec3, Quat, Vec3)> {
    if values.iter().any(|value| !value.is_finite()) {
        return None;
    }
    let m = Mat4::from_cols_array(values);
    let translation = [m.cols[3][0], m.cols[3][1], m.cols[3][2]];
    let column = |index: usize| [m.cols[index][0], m.cols[index][1], m.cols[index][2]];
    let c0 = column(0);
    let c1 = column(1);
    let c2 = column(2);
    let length = |v: Vec3| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let mut sx = length(c0);
    let sy = length(c1);
    let sz = length(c2);

    let rows = [
        [m.cols[0][0], m.cols[1][0], m.cols[2][0]],
        [m.cols[0][1], m.cols[1][1], m.cols[2][1]],
        [m.cols[0][2], m.cols[1][2], m.cols[2][2]],
    ];
    let determinant = rows[0][0] * (rows[1][1] * rows[2][2] - rows[1][2] * rows[2][1])
        - rows[0][1] * (rows[1][0] * rows[2][2] - rows[1][2] * rows[2][0])
        + rows[0][2] * (rows[1][0] * rows[2][1] - rows[1][1] * rows[2][0]);
    if determinant < 0.0 {
        sx = -sx;
    }

    if sx.abs() <= 1.0e-9 || sy <= 1.0e-9 || sz <= 1.0e-9 {
        return Some((translation, QUAT_IDENTITY, [sx, sy, sz]));
    }

    // 纯旋转矩阵（行主序）。
    let r = [
        [rows[0][0] / sx, rows[0][1] / sy, rows[0][2] / sz],
        [rows[1][0] / sx, rows[1][1] / sy, rows[1][2] / sz],
        [rows[2][0] / sx, rows[2][1] / sy, rows[2][2] / sz],
    ];
    let rotation = quat_from_rotation_rows(r);
    Some((translation, rotation, [sx, sy, sz]))
}

fn quat_from_rotation_rows(r: [[f32; 3]; 3]) -> Quat {
    let trace = r[0][0] + r[1][1] + r[2][2];
    let quat = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [
            (r[2][1] - r[1][2]) / s,
            (r[0][2] - r[2][0]) / s,
            (r[1][0] - r[0][1]) / s,
            0.25 * s,
        ]
    } else if r[0][0] > r[1][1] && r[0][0] > r[2][2] {
        let s = (1.0 + r[0][0] - r[1][1] - r[2][2]).sqrt() * 2.0;
        [
            0.25 * s,
            (r[0][1] + r[1][0]) / s,
            (r[0][2] + r[2][0]) / s,
            (r[2][1] - r[1][2]) / s,
        ]
    } else if r[1][1] > r[2][2] {
        let s = (1.0 + r[1][1] - r[0][0] - r[2][2]).sqrt() * 2.0;
        [
            (r[0][1] + r[1][0]) / s,
            0.25 * s,
            (r[1][2] + r[2][1]) / s,
            (r[0][2] - r[2][0]) / s,
        ]
    } else {
        let s = (1.0 + r[2][2] - r[0][0] - r[1][1]).sqrt() * 2.0;
        [
            (r[0][2] + r[2][0]) / s,
            (r[1][2] + r[2][1]) / s,
            0.25 * s,
            (r[1][0] - r[0][1]) / s,
        ]
    };
    normalize_quat(quat).unwrap_or(QUAT_IDENTITY)
}

/// 上 3x3 部分的逆转置（用于静态模型法线变换）。
///
/// 矩阵奇异（行列式接近 0，如某轴缩放为 0）时退回原上 3x3 线性部分。
pub(crate) fn normal_matrix(matrix: &Mat4) -> [[f32; 3]; 3] {
    let a = [
        [matrix.cols[0][0], matrix.cols[1][0], matrix.cols[2][0]],
        [matrix.cols[0][1], matrix.cols[1][1], matrix.cols[2][1]],
        [matrix.cols[0][2], matrix.cols[1][2], matrix.cols[2][2]],
    ];
    let cofactor = |row: usize, col: usize| -> f32 {
        let minor = match (row, col) {
            (0, 0) => a[1][1] * a[2][2] - a[1][2] * a[2][1],
            (0, 1) => a[1][0] * a[2][2] - a[1][2] * a[2][0],
            (0, 2) => a[1][0] * a[2][1] - a[1][1] * a[2][0],
            (1, 0) => a[0][1] * a[2][2] - a[0][2] * a[2][1],
            (1, 1) => a[0][0] * a[2][2] - a[0][2] * a[2][0],
            (1, 2) => a[0][0] * a[2][1] - a[0][1] * a[2][0],
            (2, 0) => a[0][1] * a[1][2] - a[0][2] * a[1][1],
            (2, 1) => a[0][0] * a[1][2] - a[0][2] * a[1][0],
            _ => a[0][0] * a[1][1] - a[0][1] * a[1][0],
        };
        let sign = if (row + col).is_multiple_of(2) {
            1.0
        } else {
            -1.0
        };
        sign * minor
    };
    // N = (A^-1)^T = C / det，其中 C 为余子式矩阵。
    let mut cofactors = [[0.0f32; 3]; 3];
    for (row, out_row) in cofactors.iter_mut().enumerate() {
        for (col, cell) in out_row.iter_mut().enumerate() {
            *cell = cofactor(row, col);
        }
    }
    let determinant =
        a[0][0] * cofactors[0][0] + a[0][1] * cofactors[0][1] + a[0][2] * cofactors[0][2];
    if !determinant.is_finite() || determinant.abs() <= 1.0e-12 {
        return a;
    }
    let inverse = 1.0 / determinant;
    for row in &mut cofactors {
        for cell in row {
            *cell *= inverse;
        }
    }
    cofactors
}

/// 用行主序 3x3 矩阵变换向量。
pub(crate) fn mul_mat3_vec3(matrix: &[[f32; 3]; 3], v: Vec3) -> Vec3 {
    [
        matrix[0][0] * v[0] + matrix[0][1] * v[1] + matrix[0][2] * v[2],
        matrix[1][0] * v[0] + matrix[1][1] * v[1] + matrix[1][2] * v[2],
        matrix[2][0] * v[0] + matrix[2][1] * v[1] + matrix[2][2] * v[2],
    ]
}

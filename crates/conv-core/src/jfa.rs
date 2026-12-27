//! GPU JFA（Jump Flooding）距离场积木——粒子→隐式场腿的实时核心（T-GC-03 前置）。
//!
//! 语义：N³ index 网格，点种子（index 坐标），输出每体素到最近种子的欧氏距离。
//! 判据：JFA 对点种子给出精确最近种子距离（label 平局不影响距离值），
//! `tests/jfa_gpu.rs` 用 CPU 暴力参照对拍 + 两次运行逐位确定性。
//! 注意：JFA 是近似算法（Rong-Tan 2006 口径），**已启用 JFA+1 改进趟**（step=1 跑两趟，
//! 2026-10-11：8 种子实测 7 个达精确、判据种子尾部 23 格@2.0 → 6 格@1.24），对拍带见判据测试。

use wgpu::util::DeviceExt;

pub(crate) const INVALID: u32 = u32::MAX;
const WG: u32 = 4; // workgroup_size(4,4,4)

pub struct Headless {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    /// 适配器支持 TIMESTAMP_QUERY 时的每 tick 纳秒数（`Queue::get_timestamp_period` 口径；C22 逐边计时的能力探测）
    pub timestamp_period: Option<f32>,
    /// 实际选中的适配器名 + 后端（读数四件套的"机器"口径——本机多适配器，读数必须自带指认）
    pub adapter_name: String,
}

/// 无头设备（判据/离线管线用；显示面走引擎侧 T-PH-01）。
/// **limits 取适配器实际上限**（规模第一片）：默认 `Limits::default()` 把
/// `max_storage_buffer_binding_size` 钉在 128 MiB（大网格索引缓冲 n≥124 即建不出绑定组）、
/// `max_buffer_size` 钉在 256 MiB；按适配器取上限可自适应各后端（软件光栅器低上限也能起）。
pub fn headless_device() -> Headless {
    try_headless_device().expect("no wgpu adapter")
}

/// 可失败的设备创建：供 `--gpu` 在无适配器/驱动异常时显式回退 CPU。
pub fn try_headless_device() -> Result<Headless, String> {
    // 保持旧行为：直接要 adapter 上限（512³ 需要 >128 MB 绑定）
    try_headless_device_sized(u64::MAX)
}

/// 按所需缓冲字节数分级申请 limits：小网格不要求 512 MB 绑定（部分驱动会因此多花几百 ms 协商）。
pub fn try_headless_device_sized(need_bytes: u64) -> Result<Headless, String> {
    // 先只探 Vulkan，失败再回退全后端（macOS/无 Vulkan 平台）。
    // 本机 A/B：Vulkan-only init 中位数 ~436 ms vs 全后端 ~870 ms，转换耗时不变。
    for backends in [wgpu::Backends::VULKAN, wgpu::Backends::all()] {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = backends;
        let instance = wgpu::Instance::new(desc);
        let Ok(adapter) =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
        else {
            continue;
        };
        // C22：适配器支持 TIMESTAMP_QUERY 就请求它（逐边计时要用），否则退回空特性。
        let ts = wgpu::Features::TIMESTAMP_QUERY;
        let want_ts = adapter.features().contains(ts);
        let feats = if want_ts { ts } else { wgpu::Features::empty() };
        let make_desc = |limits: wgpu::Limits| wgpu::DeviceDescriptor {
            label: Some("conv-core-headless"),
            required_features: feats,
            required_limits: limits,
            default_queue: Default::default(),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            trace: wgpu::Trace::Off,
        };
        // 512³ 的 f32 场是 537 MB，默认 limits（128 MB 绑定 / 256 MB 缓冲）会拒绝。
        // 先按 adapter 实际上限申请；失败再退回默认（128³ 及以下不受影响）。
        let supported = adapter.limits();
        let dflt = wgpu::Limits::default();
        let fits_default = need_bytes <= dflt.max_storage_buffer_binding_size
            && need_bytes <= dflt.max_buffer_size;
        let elevated = wgpu::Limits {
            max_storage_buffer_binding_size: supported.max_storage_buffer_binding_size,
            max_buffer_size: supported.max_buffer_size,
            ..wgpu::Limits::default()
        };
        let (device, queue) = if fits_default {
            match pollster::block_on(adapter.request_device(&make_desc(wgpu::Limits::default()))) {
                Ok(dq) => dq,
                Err(_) => pollster::block_on(adapter.request_device(&make_desc(elevated)))
                    .map_err(|e| format!("request_device: {e:?}"))?,
            }
        } else {
            match pollster::block_on(adapter.request_device(&make_desc(elevated))) {
                Ok(dq) => dq,
                Err(_) => {
                    pollster::block_on(adapter.request_device(&make_desc(wgpu::Limits::default())))
                        .map_err(|e| format!("request_device: {e:?}"))?
                }
            }
        };
        let timestamp_period = if want_ts {
            Some(queue.get_timestamp_period())
        } else {
            None
        };
        let info = adapter.get_info();
        return Ok(Headless {
            device,
            queue,
            timestamp_period,
            adapter_name: format!("{} ({:?})", info.name, info.backend),
        });
    }
    Err("no wgpu adapter".into())
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    step: u32,
    n: u32,
}

/// JFA 距离场（CPU 种子便捷入口）：`seeds` 为 index 坐标，返回每体素最近种子距离（index 单位）。
pub fn jfa_distance_field(
    headless: &Headless,
    seeds: &[[f32; 3]],
    n: u32,
    timer: Option<&mut crate::timer::GpuTimer>,
) -> Vec<f32> {
    crate::require_grid(n, "jfa_distance_field");
    assert!(
        !seeds.is_empty(),
        "jfa_distance_field: 种子表为空（不支持——无最近种子语义，全域将是 INF 假绿）"
    );
    let device = &headless.device;
    let count = (n * n * n) as usize;
    crate::require_device_buffer(
        device,
        (count as u64) * 4,
        "jfa_distance_field（label 缓冲，最大单缓冲）",
    );

    // label 初始化：种子所在体素写自身索引，其余 INVALID
    let mut labels = vec![INVALID; count];
    for (si, s) in seeds.iter().enumerate() {
        let (x, y, z) = (s[0] as u32, s[1] as u32, s[2] as u32);
        assert!(x < n && y < n && z < n, "seed out of grid");
        labels[(x + y * n + z * n * n) as usize] = si as u32;
    }
    let label_a = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("jfa-label-a"),
        contents: bytemuck::cast_slice(&labels),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let seeds_buf = {
        // WGSL array<vec4<f32>> 步长 16——Rust 侧必须按 16 字节填充（vec3 步长 12 会错位）
        let padded: Vec<[f32; 4]> = seeds.iter().map(|s| [s[0], s[1], s[2], 0.0]).collect();
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("jfa-seeds"),
            contents: bytemuck::cast_slice(&padded),
            usage: wgpu::BufferUsages::STORAGE,
        })
    };
    let dist_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("jfa-dist"),
        size: (count * 4) as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    jfa_run(headless, &label_a, &seeds_buf, n, &dist_buf, timer);
    readback_f32(headless, &dist_buf)
}

/// JFA 泛洪（步长 n/2..1）+ 终距离趟。label 缓冲须已按 INVALID/种子索引初始化；
/// seeds 缓冲为 array<vec4<f32>>（index 坐标）；距离写入调用方提供的 dist 缓冲（index 单位），
/// 符号与回读由调用方决定——mesh→SDF 链路因此不中断 GPU 驻留。
pub(crate) fn jfa_run(
    headless: &Headless,
    label_a: &wgpu::Buffer,
    seeds_buf: &wgpu::Buffer,
    n: u32,
    dist_buf: &wgpu::Buffer,
    mut timer: Option<&mut crate::timer::GpuTimer>,
) {
    let device = &headless.device;
    let queue = &headless.queue;
    let count = (n * n * n) as usize;

    let label_b = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("jfa-label-b"),
        size: (count * 4) as u64,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    let params = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("jfa-params"),
        size: 8,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });

    let module = device.create_shader_module(wgpu::include_wgsl!("jfa.wgsl"));
    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("jfa-bgl"),
        entries: &[
            storage_entry(0, true),
            storage_entry(1, false),
            storage_entry(2, true),
            uniform_entry(3),
            storage_entry(4, false),
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("jfa-pl"),
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });
    let pass_pipe = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("jfa-pass"),
        layout: Some(&pipeline_layout),
        module: &module,
        entry_point: Some("jfa_pass"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    });
    let dist_pipe = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("jfa-dist"),
        layout: Some(&pipeline_layout),
        module: &module,
        entry_point: Some("to_distance"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    });

    let make_bg = |label: &str, src: &wgpu::Buffer, dst: &wgpu::Buffer| {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: src.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: dst.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: seeds_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: dist_buf.as_entire_binding(),
                },
            ],
        })
    };

    let mut label_src = label_a;
    let mut label_dst = &label_b;
    let wg = n.div_ceil(WG);
    // 趟次：n/2, n/4, …, 1（plain JFA）+ 再来一趟 1（**JFA+1 改进趟**，Rong-Tan 2006 §4.2——
    // 消掉 plain JFA 的罕见传播残差；F11 修复后的 8 种子实测：判据种子 23/32768 格
    // 误差 >1 体素、max=2.0，其余 7 种子本就 ≤0.8）。代价 = 多一趟 step-1（≈ +1/log2(n)）。
    let mut steps = Vec::new();
    let mut s = n / 2;
    while s > 0 {
        steps.push(s);
        s /= 2;
    }
    steps.push(1);
    for &step in &steps {
        queue.write_buffer(&params, 0, bytemuck::bytes_of(&Params { step, n }));
        let bg = make_bg("jfa-pass-bg", label_src, label_dst);
        let mut enc =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        let tw = timer.as_deref_mut().and_then(|t| t.writes());
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: None,
                timestamp_writes: tw,
            });
            pass.set_pipeline(&pass_pipe);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(wg, wg, wg);
        }
        queue.submit([enc.finish()]);
        std::mem::swap(&mut label_src, &mut label_dst);
    }

    // 最终距离腿：label_src 现在持有最新标签
    queue.write_buffer(&params, 0, bytemuck::bytes_of(&Params { step: 0, n }));
    let dist_bg = make_bg("jfa-dist-bg", label_src, label_dst);
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    let tw = timer.and_then(|t| t.writes());
    {
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: None,
            timestamp_writes: tw,
        });
        pass.set_pipeline(&dist_pipe);
        pass.set_bind_group(0, &dist_bg, &[]);
        pass.dispatch_workgroups(wg, wg, wg);
    }
    queue.submit([enc.finish()]);
}

/// 缓冲回读（f32）。
pub(crate) fn readback_f32(headless: &Headless, buf: &wgpu::Buffer) -> Vec<f32> {
    let device = &headless.device;
    let download = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: buf.size(),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    enc.copy_buffer_to_buffer(buf, 0, &download, 0, buf.size());
    headless.queue.submit([enc.finish()]);
    let slice = download.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = slice.get_mapped_range().unwrap();
    bytemuck::allocation::pod_collect_to_vec(&data)
}

/// 缓冲回读（u32；长度 = buf.size()/4）。
pub(crate) fn readback_u32(headless: &Headless, buf: &wgpu::Buffer) -> Vec<u32> {
    readback_u32_slice(headless, buf, 0, buf.size())
}

/// 缓冲区间回读（u32）：自 `offset` 起读 `len` 字节（须为 4 的倍数）。
pub(crate) fn readback_u32_slice(
    headless: &Headless,
    buf: &wgpu::Buffer,
    offset: u64,
    len: u64,
) -> Vec<u32> {
    let device = &headless.device;
    let download = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback-slice"),
        size: len,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    enc.copy_buffer_to_buffer(buf, offset, &download, 0, len);
    headless.queue.submit([enc.finish()]);
    let slice = download.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = slice.get_mapped_range().unwrap();
    bytemuck::allocation::pod_collect_to_vec(&data)
}

/// 缓冲区间回读（f32）：自 `offset` 起读 `len` 字节（须为 4 的倍数）。
pub(crate) fn readback_f32_slice(
    headless: &Headless,
    buf: &wgpu::Buffer,
    offset: u64,
    len: u64,
) -> Vec<f32> {
    let device = &headless.device;
    let download = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback-f32-slice"),
        size: len,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    enc.copy_buffer_to_buffer(buf, offset, &download, 0, len);
    headless.queue.submit([enc.finish()]);
    let slice = download.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = slice.get_mapped_range().unwrap();
    bytemuck::allocation::pod_collect_to_vec(&data)
}

pub(crate) fn storage_entry(binding: u32, read_only: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            min_binding_size: None,
            has_dynamic_offset: false,
        },
        count: None,
    }
}

pub(crate) fn uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            min_binding_size: None,
            has_dynamic_offset: false,
        },
        count: None,
    }
}

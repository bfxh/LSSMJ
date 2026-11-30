//! 深度契约验证件入口：环绕机位 × 四种策略 + 转镜头稳定性 + 深度缓冲量化。

use depth_contract::contact::{
    blur, compare, ground_truth, shade, ss_contact, ssao, world_pos, Light,
};
use depth_contract::math::quant_error;
use depth_contract::png::{hstack, vstack, write_rgb};
use depth_contract::render::{crawl, l1, render, Img, Mode, Render};
use depth_contract::scene::{
    base_camera, edge_camera, occluder_camera, occluder_scene, orbit_camera, testbed_scene,
};
use depth_contract::tiled::{render_tiled, render_tiled_with, TileOpts};
use depth_contract::math::Vec3;

use std::path::PathBuf;
use std::time::Instant;

const W: usize = 720;
const H: usize = 400;
const LAMBDA: f32 = 0.05;
const NEAR: f32 = 0.05;
const FAR: f32 = 1000.0;

fn main() -> std::io::Result<()> {
    let out_dir = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("out"));
    std::fs::create_dir_all(&out_dir)?;

    // 单格重跑：`depth-contract out adapt` 只跑第十格，省得为了看一张表等全量。
    match std::env::args().nth(2).as_deref() {
        Some("grid") => {
            grid_suite(&out_dir)?;
            return Ok(());
        }
        Some("adapt") => {
            adapt_suite(&out_dir)?;
            return Ok(());
        }
        Some("bounce2") => {
            bounce2_suite(&out_dir)?;
            return Ok(());
        }
        Some("moment") => {
            moment_suite(&out_dir)?;
            return Ok(());
        }
        Some("exact") => {
            exact_suite(&out_dir)?;
            return Ok(());
        }
        Some("ssr") => {
            ssr_suite(&out_dir)?;
            return Ok(());
        }
        Some("rprobe") => {
            rprobe_suite(&out_dir)?;
            return Ok(());
        }
        Some("planar") => {
            planar_suite(&out_dir)?;
            return Ok(());
        }
        Some("hybrid") => {
            hybrid_suite(&out_dir)?;
            return Ok(());
        }
        Some("blend") => {
            blend_suite(&out_dir)?;
            return Ok(());
        }
        Some("rough") => {
            rough_suite(&out_dir)?;
            return Ok(());
        }
        Some("roughmix") => {
            roughmix_suite(&out_dir)?;
            return Ok(());
        }
        Some("rbal") => {
            rbal_suite(&out_dir)?;
            return Ok(());
        }
        Some("matb") => {
            matb_suite(&out_dir)?;
            return Ok(());
        }
        Some("matb2") => {
            matb2_suite(&out_dir)?;
            return Ok(());
        }
        Some("alb") => {
            alb_suite(&out_dir)?;
            return Ok(());
        }
        Some("albw") => {
            pw_suite(&out_dir)?;
            return Ok(());
        }
        Some("jw") => {
            jw_suite(&out_dir)?;
            return Ok(());
        }
        Some("errfloor") => {
            er_suite(&out_dir)?;
            return Ok(());
        }
        Some("hit15") => {
            hit15_suite(&out_dir)?;
            return Ok(());
        }
        Some("res31") => {
            res31_suite(&out_dir)?;
            return Ok(());
        }
        Some("hitpos") => {
            hitpos_suite(&out_dir)?;
            return Ok(());
        }
        Some("reshade") => {
            reshade_suite(&out_dir)?;
            return Ok(());
        }
        Some("reshb") => {
            reshb_suite(&out_dir)?;
            return Ok(());
        }
        Some("q34") => {
            q34_suite(&out_dir)?;
            return Ok(());
        }
        Some("q43") => {
            q43_suite(&out_dir)?;
            return Ok(());
        }
        Some("q44") => {
            q44_suite(&out_dir)?;
            return Ok(());
        }
        Some("q45") => {
            q45_suite(&out_dir)?;
            return Ok(());
        }
        Some("q46") => {
            q46_suite(&out_dir)?;
            return Ok(());
        }
        Some("q47") => {
            q47_suite(&out_dir)?;
            return Ok(());
        }
        Some("q48") => {
            q48_suite(&out_dir)?;
            return Ok(());
        }
        Some("q49") => {
            q49_suite(&out_dir)?;
            return Ok(());
        }
        Some("q50") => {
            q50_suite(&out_dir)?;
            return Ok(());
        }
        Some("q51") => {
            q51_suite(&out_dir)?;
            return Ok(());
        }
        Some("q52") => {
            q52_suite(&out_dir)?;
            return Ok(());
        }
        Some("q53") => {
            q53_suite(&out_dir)?;
            return Ok(());
        }
        Some("q54") => {
            q54_suite(&out_dir)?;
            return Ok(());
        }
        Some("q55") => {
            q55_suite(&out_dir)?;
            return Ok(());
        }
        Some("q56") => {
            q56_suite(&out_dir)?;
            return Ok(());
        }
Some("q59") => {
        q59_suite(&out_dir)?;
        return Ok(());
    }
        Some("q61") => {
            q61_suite(&out_dir)?;
            return Ok(());
        }
        Some("q60") => {
            q60_suite(&out_dir)?;
            return Ok(());
        }
        Some("q58") => {
            q58_suite(&out_dir)?;
            return Ok(());
        }
        Some("q57") => {
            q57_suite(&out_dir)?;
            return Ok(());
        }
        Some("q42") => {
            q42_suite(&out_dir)?;
            return Ok(());
        }
        Some("q41") => {
            q41_suite(&out_dir)?;
            return Ok(());
        }
        Some("q40") => {
            q40_suite(&out_dir)?;
            return Ok(());
        }
        Some("q39") => {
            q39_suite(&out_dir)?;
            return Ok(());
        }
        Some("q38") => {
            q38_suite(&out_dir)?;
            return Ok(());
        }
        Some("q37") => {
            q37_suite(&out_dir)?;
            return Ok(());
        }
        Some("q36") => {
            q36_suite(&out_dir)?;
            return Ok(());
        }
        Some("q35") => {
            q35_suite(&out_dir)?;
            return Ok(());
        }
        _ => {}
    }

    let scene = testbed_scene();
    println!(
        "场景：{} 三角形 / {} 高斯 / λ = {:.3} m / {}×{}",
        scene.tris.len(),
        scene.splats.len(),
        LAMBDA,
        W,
        H
    );
    println!("leak = 把遮挡面之后的质量画出来（透光）; lost = 把面之前的质量丢掉（黑洞）");
    println!();
    println!(
        "{:<7} {:<11} {:>10} {:>10} {:>6} {:>6} {:>7}",
        "angle", "mode", "leak", "lost", "holes", "hard", "L1/clip"
    );

    let mut csv = String::from(
        "angle,mode,leak_alpha,lost_alpha,hole_splats,partial_splats,hard_edges,drawn_splats,l1_vs_clip\n",
    );

    let angles: [f32; 5] = [0.0, 15.0, 30.0, 45.0, 60.0];

    for angle in angles {
        let cam = orbit_camera(angle, W, H);
        let mut panels: Vec<(usize, usize, Vec<u8>)> = Vec::new();
        let mut clip_img: Option<Img> = None;

        for mode in Mode::all() {
            let r = render(&scene, &cam, mode, LAMBDA);
            if mode == Mode::Clip {
                clip_img = Some(Img { w: r.img.w, h: r.img.h, rgb: r.img.rgb.clone() });
            }
            write_rgb(&out_dir.join(format!("f{:03}_{}.png", angle as i32, mode.label())), W, H, &r.img.rgb)?;
            panels.push((W, H, r.img.rgb));
        }

        let ref_img = clip_img.expect("clip 参考缺失");
        for mode in Mode::all() {
            let r = render(&scene, &cam, mode, LAMBDA);
            let m = r.metrics;
            let err = l1(&r.img, &ref_img);
            println!(
                "{angle:>5.1}  {:<11} {:>10.1} {:>10.1} {:>6} {:>6} {:>7.2}",
                mode.label(),
                m.leak_alpha,
                m.lost_alpha,
                m.hole_splats,
                m.hard_edges,
                err
            );
            csv.push_str(&format!(
                "{angle},{},{:.2},{:.2},{},{},{},{},{:.3}\n",
                mode.label(),
                m.leak_alpha,
                m.lost_alpha,
                m.hole_splats,
                m.partial_splats,
                m.hard_edges,
                m.splats_drawn,
                err
            ));
        }

        let refs: Vec<&[u8]> = panels.iter().map(|p| p.2.as_slice()).collect();
        let (sw, sh, srgb) = hstack(W, H, &refs, 4, [0, 0, 0]);
        write_rgb(&out_dir.join(format!("sheet_{:03}.png", angle as i32)), sw, sh, &srgb)?;
        println!();
    }

    // === 转镜头稳定性 ===
    // 真正的闪烁不是"整颗高斯出不出手"（那在 0.2° 内几乎不变，0.001 量级测不出来），
    // 而是同一块实体表面上，覆盖率在相邻帧之间跳变 —— 也就是锯齿在爬。
    println!("=== 转镜头爬行（30.0°→30.2°→30.4°，实体表面覆盖率跳变 >0.35 的像素）===");
    println!("{:<11} {:>10} {:>10} {:>10}", "mode", "30→30.2", "30.2→30.4", "合计");
    for mode in [Mode::Naive, Mode::RayBinary, Mode::Clip] {
        let mut frames: Vec<Render> = Vec::new();
        for ang in [30.0, 30.2, 30.4] {
            frames.push(render(&scene, &orbit_camera(ang, W, H), mode, LAMBDA));
        }
        let d1 = crawl(&frames[0], &frames[1], 0.35);
        let d2 = crawl(&frames[1], &frames[2], 0.35);
        println!("{:<11} {:>10} {:>10} {:>10}", mode.label(), d1, d2, d1 + d2);
    }
    println!();

    const FW: usize = 480;
    const FH: usize = 267;
    let mut rows: Vec<(usize, usize, Vec<u8>)> = Vec::new();
    for mode in [Mode::Naive, Mode::Clip] {
        let mut ps: Vec<Vec<u8>> = Vec::new();
        for ang in [30.0, 30.2, 30.4] {
            ps.push(render(&scene, &orbit_camera(ang, FW, FH), mode, LAMBDA).img.rgb);
        }
        let refs: Vec<&[u8]> = ps.iter().map(|p| p.as_slice()).collect();
        let (w2, h2, rgb2) = hstack(FW, FH, &refs, 4, [0, 0, 0]);
        rows.push((w2, h2, rgb2));
    }
    let row_refs: Vec<&[u8]> = rows.iter().map(|r| r.2.as_slice()).collect();
    let (fw, fh, frgb) = vstack(rows[0].0, &row_refs, rows[0].1, 8, [40, 40, 40]);
    write_rgb(&out_dir.join("flicker.png"), fw, fh, &frgb)?;

    // === 深度缓冲量化误差（解析值，模拟真实的 D24 / D16） ===
    println!("=== 深度缓冲量化误差（反向 Z, near={NEAR}, far={FAR:.0}）===");
    println!("{:>8} {:>14} {:>14}", "距离(m)", "D24 误差(m)", "D16 误差(m)");
    for z in [10.0f32, 50.0, 100.0, 300.0, 800.0] {
        println!(
            "{:>8.0} {:>14.4} {:>14.4}",
            z,
            quant_error(z, NEAR, FAR, 24),
            quant_error(z, NEAR, FAR, 16)
        );
    }
    println!("（本场景只有 6.5 m，所以实测看不出差别；危险全在远景，且按 z² 增长）");

    // 高分辨率近景
    let cam = orbit_camera(20.0, 1280, 720);
    for mode in Mode::all() {
        let r = render(&scene, &cam, mode, LAMBDA);
        write_rgb(&out_dir.join(format!("hero_{}.png", mode.label())), 1280, 720, &r.img.rgb)?;
    }

    // 贴脸放大：高斯压在立方体表面时的边界（锯齿在这里最明显）
    const ZW: usize = 420;
    const ZH: usize = 360;
    let cam = edge_camera(20.0, ZW, ZH);
    let mut ps: Vec<Vec<u8>> = Vec::new();
    for mode in [Mode::Naive, Mode::RayBinary, Mode::Clip] {
        let r = render(&scene, &cam, mode, LAMBDA);
        write_rgb(&out_dir.join(format!("edge_{}.png", mode.label())), ZW, ZH, &r.img.rgb)?;
        ps.push(r.img.rgb);
    }
    let refs: Vec<&[u8]> = ps.iter().map(|p| p.as_slice()).collect();
    let (ew, eh, ergb) = hstack(ZW, ZH, &refs, 4, [0, 0, 0]);
    write_rgb(&out_dir.join("edge_zoom.png"), ew, eh, &ergb)?;

    std::fs::write(out_dir.join("metrics.csv"), csv)?;

    // ============ tile 化 + 早期剔除：耗时与带宽 ============
    perf_suite(&out_dir)?;

    // ============ 接触感：解析真值 vs 屏幕空间 ============
    contact_suite(&out_dir)?;

    // ============ 反弹光：一次弹射够不够 ============
    gi_suite(&out_dir)?;

    // ============ 环境光：捕获 cubemap → SH9 → 金属 ============
    ibl_suite(&out_dir)?;

    // ============ 探针：位置、自身几何的身份、插值、接缝 ============
    probe_suite(&out_dir)?;

    // ============ 探针的消费方：SH9 接进 gi.rs 环境项 ============
    consume_suite(&out_dir)?;

    // ============ 二次弹射：把上一格的算术投影变成实测 ============
    bounce2_suite(&out_dir)?;
    moment_suite(&out_dir)?;
    exact_suite(&out_dir)?;
    ssr_suite(&out_dir)?;
    rprobe_suite(&out_dir)?;
    planar_suite(&out_dir)?;
    hybrid_suite(&out_dir)?;
    blend_suite(&out_dir)?;
    rough_suite(&out_dir)?;
    roughmix_suite(&out_dir)?;
    rbal_suite(&out_dir)?;
    matb_suite(&out_dir)?;
    matb2_suite(&out_dir)?;
    alb_suite(&out_dir)?;
    pw_suite(&out_dir)?;
    jw_suite(&out_dir)?;
    er_suite(&out_dir)?;
    hit15_suite(&out_dir)?;
    res31_suite(&out_dir)?;
    hitpos_suite(&out_dir)?;
    reshade_suite(&out_dir)?;
    reshb_suite(&out_dir)?;
    q34_suite(&out_dir)?;
    q35_suite(&out_dir)?;
    q36_suite(&out_dir)?;
    q37_suite(&out_dir)?;
    q38_suite(&out_dir)?;
    q39_suite(&out_dir)?;
    q40_suite(&out_dir)?;
    q41_suite(&out_dir)?;
    q42_suite(&out_dir)?;
    q43_suite(&out_dir)?;
    q44_suite(&out_dir)?;
    q45_suite(&out_dir)?;
    q46_suite(&out_dir)?;
    q47_suite(&out_dir)?;
    q48_suite(&out_dir)?;
    q49_suite(&out_dir)?;
    q50_suite(&out_dir)?;
    q51_suite(&out_dir)?;
    q52_suite(&out_dir)?;
    q53_suite(&out_dir)?;
    q54_suite(&out_dir)?;
    q55_suite(&out_dir)?;
    q56_suite(&out_dir)?;
    q57_suite(&out_dir)?;
    q58_suite(&out_dir)?;
    q59_suite(&out_dir)?;
    q60_suite(&out_dir)?;
    q61_suite(&out_dir)?;

    // ============ 面片怎么划分：自适应细分 ============
    adapt_suite(&out_dir)?;

    // ============ 栅格：间距、层位、体内节点 ============
    grid_suite(&out_dir)?;

    println!("产物在 {}", out_dir.display());
    Ok(())
}

/// 反弹光这一格：同一场景，只变"间接光算到什么程度"。
///
/// 全部用解析求交（不经过深度缓冲），这样"间接光对不对"不会被上一格的
/// 光栅近似污染。分辨率刻意压低（GI 天然低频），省下来的预算全给采样数。
fn gi_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{render_gi, trace_primary, tonemap, GiMode};

    const GW: usize = 240;
    const GH: usize = 160;
    const SMP: usize = 16;
    const EXPOSURE: f32 = 2.6;

    let mut scene = depth_contract::gi::GiScene::corner();
    let cam = base_camera(GW, GH);

    // 第一步：面片自己的辐亮度（一次弹射的"光源"）
    let t0 = Instant::now();
    scene.build_bounce_radiance(8);
    let prep_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let t1 = Instant::now();
    let direct = render_gi(&scene, &cam, GiMode::Direct, SMP, 1);
    let direct_ms = t1.elapsed().as_secs_f64() * 1000.0;
    let denv = render_gi(&scene, &cam, GiMode::DirectEnv, SMP, 1);
    let t2 = Instant::now();
    let rad1 = render_gi(&scene, &cam, GiMode::Rad1, SMP, 1);
    let rad1_ms = t2.elapsed().as_secs_f64() * 1000.0;

    let pt1 = render_gi(&scene, &cam, GiMode::Pt(1), SMP, 1);
    let pt2 = render_gi(&scene, &cam, GiMode::Pt(2), SMP, 1);
    // 参比图单独加采样：16 spp 的噪点会被误读成"算法差"，其实只是采样不够
    let pt4 = render_gi(&scene, &cam, GiMode::Pt(4), 128, 1);

    // 面片粒度：这套方法唯一的精度旋钮
    let mut scene2 = depth_contract::gi::GiScene::corner_detail(2);
    let t3 = Instant::now();
    scene2.build_bounce_radiance(8);
    let rad1_fine = render_gi(&scene2, &cam, GiMode::Rad1, SMP, 1);
    let fine_ms = t3.elapsed().as_secs_f64() * 1000.0 - prep_ms;
    let mut e_fine = 0.0f64;
    let mut e_fine_c = 0.0f64;
    for i in 0..GW * GH {
        e_fine += (depth_contract::gi::luma(rad1_fine.rgb[i]) as f64
            - depth_contract::gi::luma(pt2.rgb[i]) as f64)
            .abs();
        e_fine_c += (rad1_fine.rgb[i].x - rad1_fine.rgb[i].z
            - (pt2.rgb[i].x - pt2.rgb[i].z))
            .abs() as f64;
    }
    e_fine /= (GW * GH) as f64;
    e_fine_c /= (GW * GH) as f64;

    // 背光面掩码：方块（prim 1）朝 +x 的那个面
    let mask: Vec<bool> = (0..GW * GH)
        .map(|i| direct.prim[i] == 1 && direct.normal[i].x > 0.9)
        .collect();
    let n_mask = mask.iter().filter(|b| **b).count().max(1);
    let mean = |img: &depth_contract::gi::GiImage| -> (f64, f64, f64) {
        let mut lum = 0.0f64;
        let mut dead = 0usize;
        let mut rb = 0.0f64;
        for i in 0..GW * GH {
            if !mask[i] {
                continue;
            }
            let v = img.rgb[i];
            lum += depth_contract::gi::luma(v) as f64;
            if depth_contract::gi::luma(v) < 0.005 {
                dead += 1;
            }
            rb += (v.x - v.z) as f64;
        }
        (lum / n_mask as f64, dead as f64 / n_mask as f64, rb / n_mask as f64)
    };

    let (d_lum, d_dead, d_rb) = mean(&direct);
    let (de_lum, de_dead, de_rb) = mean(&denv);
    let (r_lum, r_dead, r_rb) = mean(&rad1);
    let (_p1_lum, _, _p1_rb) = mean(&pt1);
    let (p2_lum, p2_dead, p2_rb) = mean(&pt2);
    let (p4_lum, p4_dead, p4_rb) = mean(&pt4);

    // 全图误差。对齐同一个物理量：rad1 和 denv 都跟 "PT 2 顶点"（=直射+环境+一次弹射）比
    let mut e_rad = 0.0f64;
    let mut e_denv = 0.0f64;
    let mut e_rad_c = 0.0f64;
    for i in 0..GW * GH {
        let a = depth_contract::gi::luma(rad1.rgb[i]) as f64;
        let b = depth_contract::gi::luma(pt2.rgb[i]) as f64;
        let c = depth_contract::gi::luma(denv.rgb[i]) as f64;
        e_rad += (a - b).abs();
        e_denv += (c - b).abs();
        e_rad_c += (rad1.rgb[i].x - rad1.rgb[i].z - (pt2.rgb[i].x - pt2.rgb[i].z)).abs() as f64;
    }
    let np = (GW * GH) as f64;
    let e_rad = e_rad / np;
    let e_denv = e_denv / np;
    let e_rad_c = e_rad_c / np;

    println!();
    println!("=== 反弹光（{GW}×{GH}，{SMP} 采样，背光面 = 方块 +x 面）===");
    println!(
        "{:<14} {:>10} {:>9} {:>12} {:>10} {:>14}",
        "方案", "背光面亮度", "占 PT4", "死黑(<0.005)", "R−B 色偏", "全图 MAE vs PT2"
    );
    for (name, lum, dead, rb, mae) in [
        ("只有直射", d_lum, d_dead, d_rb, 0.0),
        ("直射+常量环境", de_lum, de_dead, de_rb, e_denv),
        ("面片 1 弹射", r_lum, r_dead, r_rb, e_rad),
        ("PT 2 顶点", p2_lum, p2_dead, p2_rb, 0.0),
        ("PT 4 顶点", p4_lum, p4_dead, p4_rb, 0.0),
    ] {
        println!(
            "{:<14} {:>10.4} {:>8.1}% {:>11.1}% {:>10.4} {:>14.4}",
            name,
            lum,
            if p4_lum > 0.0 { lum / p4_lum * 100.0 } else { 0.0 },
            dead * 100.0,
            rb,
            mae
        );
    }
    println!(
        "全图 MAE（对齐 PT 2 顶点）：面片 1 弹射 = {:.4}（解法误差）; 直射+常量环境 = {:.4}（物理缺口）",
        e_rad, e_denv
    );
    println!("面片法全图色偏误差（R−B）vs PT 2 顶点 = {:.4}", e_rad_c);
    println!(
        "面片粒度：221 片 → MAE {:.4} / 色偏 {:.4}（{:.0} ms）；{} 片 → MAE {:.4} / 色偏 {:.4}（{:.0} ms）",
        e_rad,
        e_rad_c,
        rad1_ms,
        scene2.patches.len(),
        e_fine,
        e_fine_c,
        fine_ms
    );
    println!(
        "弹射次数：直射 {:.4} → 1 弹射 {:.4}（PT 3 弹射的 {:.0}%）→ 3 弹射 {:.4}",
        d_lum,
        p2_lum,
        if p4_lum > 0.0 { p2_lum / p4_lum * 100.0 } else { 0.0 },
        p4_lum
    );
    println!(
        "耗时：面片预处理（{} 片）{:.1} ms / 只有直射 {:.1} ms / 面片 1 弹射 {:.1} ms",
        scene.patches.len(),
        prep_ms,
        direct_ms,
        rad1_ms
    );
    let _ = trace_primary; // 保留：换机位/查掩码时用

    // 出图：直射 / 常量环境 / 面片 1 弹射 / PT4 + 四联
    let mut imgs: Vec<Vec<u8>> = Vec::new();
    for (name, img) in [
        ("gi_direct", &direct),
        ("gi_denv", &denv),
        ("gi_rad1", &rad1),
        ("gi_pt4", &pt4),
    ] {
        let mut rgb = vec![0u8; GW * GH * 3];
        for i in 0..GW * GH {
            tonemap(img.rgb[i], EXPOSURE, &mut rgb, i);
        }
        write_rgb(&out_dir.join(format!("{name}.png")), GW, GH, &rgb)?;
        imgs.push(rgb);
    }
    let refs: Vec<&[u8]> = imgs.iter().map(|p| p.as_slice()).collect();
    let (sw, sh, srgb) = hstack(GW, GH, &refs, 6, [0, 0, 0]);
    write_rgb(&out_dir.join("gi_strip.png"), sw, sh, &srgb)?;

    // 只画"间接"这一项，放大到能看见它在哪落地
    let mut rgb = vec![0u8; GW * GH * 3];
    for i in 0..GW * GH {
        let d = rad1.rgb[i] - direct.rgb[i];
        let v = Vec3::new(d.x * 6.0, d.y * 6.0, d.z * 6.0);
        tonemap(v, 1.0, &mut rgb, i);
    }
    write_rgb(&out_dir.join("gi_indirect.png"), GW, GH, &rgb)?;

    std::fs::write(
        out_dir.join("gi.csv"),
        format!(
            "method,dark_face_luma,dead_black,r_minus_b,mae_vs_pt2\n{}\n{}\n{}\n{}\n{}\n",
            format!("direct,{d_lum},{d_dead},{d_rb},0"),
            format!("denv,{de_lum},{de_dead},{de_rb},{e_denv}"),
            format!("rad1,{r_lum},{r_dead},{r_rb},{e_rad}"),
            format!("pt2,{p2_lum},{p2_dead},{p2_rb},0"),
            format!("pt4,{p4_lum},{p4_dead},{p4_rb},0")
        ),
    )?;

    Ok(())
}

fn contact_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    const CW: usize = 760;
    const CH: usize = 500;
    let scene = testbed_scene();
    let cam = base_camera(CW, CH);
    let (r, _) = render_tiled(&scene, &cam, LAMBDA, 16);
    let light = Light::sun();
    let bmin = Vec3::new(-1.0, 0.0, -1.0);
    let bmax = Vec3::new(1.0, 2.0, 1.0);

    // 接收面深度：有 mesh 用 mesh，没有就用 splat 层自己的深度
    let recv: Vec<f32> = r
        .depth
        .iter()
        .zip(r.splat_depth.iter())
        .map(|(d, s)| if d.is_finite() { *d } else { *s })
        .collect();

    let gt = ground_truth(&recv, &cam, &light, bmin, bmax, 16);
    let ao = blur(&ssao(&recv, &cam, 0.60, 24), CW, CH, 2);
    let ct035 = blur(&ss_contact(&recv, &cam, &light, 0.35, 20, 0.02, 0.60), CW, CH, 2);
    let ct080 = blur(&ss_contact(&recv, &cam, &light, 0.80, 24, 0.02, 1.20), CW, CH, 2);
    let ct120 = blur(&ss_contact(&recv, &cam, &light, 1.20, 28, 0.02, 2.00), CW, CH, 2);
    let ct = &ct080;

    // 比较范围：立方体周围 3 m 内的接收面
    let mut mask = vec![false; CW * CH];
    let mut n_mesh = 0usize;
    let mut n_splat = 0usize;
    let mut n_splat_near = 0usize;
    for y in 0..CH {
        for x in 0..CW {
            let i = y * CW + x;
            if !recv[i].is_finite() {
                continue;
            }
            let p = world_pos(&cam, x, y, recv[i]);
            if r.depth[i].is_finite() {
                n_mesh += 1;
            } else {
                n_splat += 1;
            }
            let dx = (p.x.abs() - 1.0).max(0.0);
            let dz = (p.z.abs() - 1.0).max(0.0);
            let d2 = (dx * dx + dz * dz).sqrt();
            if d2 < 3.0 && p.y < 1.6 {
                mask[i] = true;
                if !r.depth[i].is_finite() {
                    n_splat_near += 1;
                }
            }
        }
    }

    let e_none = compare(&vec![1.0f32; CW * CH], &gt, &mask);
    let e_ao = compare(&ao, &gt, &mask);
    let e_035 = compare(&ct035, &gt, &mask);
    let e_ct = compare(&ct, &gt, &mask);
    let e_120 = compare(&ct120, &gt, &mask);

    // 分层：同样一套误差，分别只算在 mesh 接收面和 splat 接收面上。
    // 这两个必须分开报 —— 它们的"深度质量"根本不是一个量级。
    let mut mesh_mask = vec![false; CW * CH];
    let mut splat_mask = vec![false; CW * CH];
    for i in 0..CW * CH {
        if !mask[i] {
            continue;
        }
        if r.depth[i].is_finite() {
            mesh_mask[i] = true;
        } else {
            splat_mask[i] = true;
        }
    }
    let e_ct_mesh = compare(&ct, &gt, &mesh_mask);
    let e_ct_splat = compare(&ct, &gt, &splat_mask);
    let e_ao_mesh = compare(&ao, &gt, &mesh_mask);
    let e_ao_splat = compare(&ao, &gt, &splat_mask);

    // 只让 mesh 接收遮蔽，splat 层原样通过
    let ct_mesh_only: Vec<f32> = (0..CW * CH)
        .map(|i| if r.depth[i].is_finite() { ct[i] } else { 1.0 })
        .collect();
    let e_ct_mo_splat = compare(&ct_mesh_only, &gt, &splat_mask);

    println!();
    println!("=== 接触遮蔽（{CW}×{CH}，解析真值 16 采样）===");
    println!(
        "接收面：mesh {} 像素 / splat {} 像素（其中立方体 3 m 内 {} 个）",
        n_mesh, n_splat, n_splat_near
    );
    println!(
        "{:<16} {:>8} {:>10} {:>10}",
        "方案", "MAE", "漏遮蔽(浮)", "错遮蔽(脏)"
    );
    for (name, e) in [
        ("不遮蔽（现状）", &e_none),
        ("AO 0.60m", &e_ao),
        ("接触 0.35m", &e_035),
        ("接触 0.80m", &e_ct),
        ("接触 1.20m", &e_120),
    ] {
        println!(
            "{:<16} {:>8.3} {:>9.1}% {:>9.1}%",
            name,
            e.mae,
            e.missed * 100.0,
            e.false_shadow * 100.0
        );
    }

    // 分层误差：同一个算法，接收面换一层，数字立刻变脸
    println!();
    println!("=== 同一算法，按接收面分层 ===");
    println!(
        "{:<20} {:>8} {:>10} {:>10} {:>10}",
        "方案 / 接收面", "MAE", "漏遮蔽", "错遮蔽", "像素"
    );
    let e_none_mesh = compare(&vec![1.0f32; CW * CH], &gt, &mesh_mask);
    let e_none_splat = compare(&vec![1.0f32; CW * CH], &gt, &splat_mask);
    for (name, e) in [
        ("不遮蔽 / mesh", &e_none_mesh),
        ("不遮蔽 / splat", &e_none_splat),
        ("AO / mesh", &e_ao_mesh),
        ("AO / splat", &e_ao_splat),
        ("接触 0.80m / mesh", &e_ct_mesh),
        ("接触 0.80m / splat", &e_ct_splat),
        ("接触(mesh 专用) / splat", &e_ct_mo_splat),
    ] {
        println!(
            "{:<20} {:>8.3} {:>9.1}% {:>9.1}% {:>10}",
            name,
            e.mae,
            e.missed * 100.0,
            e.false_shadow * 100.0,
            e.n
        );
    }

    // AO 到底算出了什么：分位数（如果它全在 0.95 以上，等于没做）
    println!();
    let mut hist = [0usize; 10];
    let mut ao_sum = 0.0f64;
    for i in 0..CW * CH {
        if !mesh_mask[i] {
            continue;
        }
        ao_sum += ao[i] as f64;
        hist[((ao[i] * 10.0) as usize).min(9)] += 1;
    }
    let n_mesh_mask = mesh_mask.iter().filter(|b| **b).count().max(1);
    print!("AO 值分布（mesh 接收面，均值 {:.3}）：", ao_sum / n_mesh_mask as f64);
    for k in 0..10 {
        print!(" [{:.1}–{:.1}] {:.1}%", k as f32 / 10.0, (k + 1) as f32 / 10.0, hist[k] as f32 / n_mesh_mask as f32 * 100.0);
    }
    println!();

    // splat 层深度到底有多"糙"：相邻像素的深度跳变
    let mut jumps: Vec<f32> = Vec::new();
    for y in 0..CH {
        for x in 0..CW - 1 {
            let i = y * CW + x;
            if r.depth[i].is_finite() || r.depth[i + 1].is_finite() {
                continue;
            }
            if !r.splat_depth[i].is_finite() || !r.splat_depth[i + 1].is_finite() {
                continue;
            }
            jumps.push((r.splat_depth[i] - r.splat_depth[i + 1]).abs());
        }
    }
    jumps.sort_by(|a, b| a.partial_cmp(b).unwrap());
    if !jumps.is_empty() {
        let q = |p: f32| jumps[((jumps.len() - 1) as f32 * p) as usize];
        println!(
            "splat 层相邻像素深度跳变（{} 对）：中位 {:.3} m / p90 {:.3} m / p99 {:.3} m / 最大 {:.3} m",
            jumps.len(),
            q(0.5),
            q(0.9),
            q(0.99),
            jumps[jumps.len() - 1]
        );
    }

    // 分带亮度剖面：沿"离物体的距离"看，站住的物体在 0–0.5 m 内必须暗下去
    println!();
    println!(
        "{:<12} {:>9} {:>8} {:>9} {:>9} {:>9} {:>9}",
        "离物体(m)", "不遮蔽", "AO", "接触0.35", "接触0.80", "接触1.20", "真值"
    );
    let bands = [0.0f32, 0.25, 0.5, 1.0, 1.6, 2.6];
    for k in 0..bands.len() - 1 {
        let (lo, hi) = (bands[k], bands[k + 1]);
        let mut acc = [0.0f64; 6];
        let mut cnt = 0usize;
        for y in 0..CH {
            for x in 0..CW {
                let i = y * CW + x;
                if !mask[i] {
                    continue;
                }
                let p = world_pos(&cam, x, y, recv[i]);
                if p.y > 0.05 {
                    continue; // 只看地面
                }
                let dx = (p.x.abs() - 1.0).max(0.0);
                let dz = (p.z.abs() - 1.0).max(0.0);
                let d = (dx * dx + dz * dz).sqrt();
                if d < lo || d >= hi {
                    continue;
                }
                let lum = |i: usize| {
                    (r.img.rgb[i * 3] as f64 + r.img.rgb[i * 3 + 1] as f64 + r.img.rgb[i * 3 + 2] as f64)
                        / 3.0
                };
                let vis = [1.0f32, ao[i], ct035[i], ct[i], ct120[i], gt[i]];
                for k2 in 0..6 {
                    acc[k2] += lum(i) * (1.0 - 0.72 * (1.0 - vis[k2]) as f64);
                }
                cnt += 1;
            }
        }
        if cnt == 0 {
            continue;
        }
        println!(
            "{:<12} {:>9.1} {:>8.1} {:>9.1} {:>9.1} {:>9.1} {:>9.1}",
            format!("{lo:.2}–{hi:.2}"),
            acc[0] / cnt as f64,
            acc[1] / cnt as f64,
            acc[2] / cnt as f64,
            acc[3] / cnt as f64,
            acc[4] / cnt as f64,
            acc[5] / cnt as f64
        );
    }

    // 出图：五联（多一张"只遮蔽 mesh"）+ 差值
    let panels: [(&str, &Vec<f32>); 5] = [
        ("none", &vec![1.0f32; CW * CH]),
        ("ao", &ao),
        ("ssct", &ct),
        ("ssctmesh", &ct_mesh_only),
        ("gt", &gt),
    ];
    let mut imgs: Vec<Vec<u8>> = Vec::new();
    for (name, vis) in panels.iter() {
        let mut rgb = r.img.rgb.clone();
        shade(&mut rgb, vis, 0.72);
        write_rgb(&out_dir.join(format!("base_{name}.png")), CW, CH, &rgb)?;
        imgs.push(rgb);
    }
    let refs: Vec<&[u8]> = imgs.iter().map(|p| p.as_slice()).collect();
    let (sw, sh, srgb) = hstack(CW, CH, &refs, 6, [0, 0, 0]);
    write_rgb(&out_dir.join("base_strip.png"), sw, sh, &srgb)?;

    // 差值：接触阴影 vs 真值（红=该暗没暗，蓝=不该暗却暗）
    let mut d = vec![0u8; CW * CH * 3];
    for i in 0..CW * CH {
        let diff = ct[i] - gt[i];
        if diff < -0.15 {
            d[i * 3] = 220; // 少遮（浮）
        } else if diff > 0.15 {
            d[i * 3 + 2] = 220; // 多遮（脏）
        }
    }
    write_rgb(&out_dir.join("base_diff.png"), CW, CH, &d)?;

    std::fs::write(
        out_dir.join("contact.csv"),
        format!(
            "method,layer,mae,missed,false_shadow,n\nnone,all,{},{},{},{}\nao_060,all,{},{},{},{}\nssct_035,all,{},{},{},{}\nssct_080,all,{},{},{},{}\nssct_120,all,{},{},{},{}\nnone,mesh,{},{},{},{}\nnone,splat,{},{},{},{}\nao_060,mesh,{},{},{},{}\nao_060,splat,{},{},{},{}\nssct_080,mesh,{},{},{},{}\nssct_080,splat,{},{},{},{}\nssct_meshonly,splat,{},{},{},{}\n",
            e_none.mae, e_none.missed, e_none.false_shadow, e_none.n,
            e_ao.mae, e_ao.missed, e_ao.false_shadow, e_ao.n,
            e_035.mae, e_035.missed, e_035.false_shadow, e_035.n,
            e_ct.mae, e_ct.missed, e_ct.false_shadow, e_ct.n,
            e_120.mae, e_120.missed, e_120.false_shadow, e_120.n,
            e_none_mesh.mae, e_none_mesh.missed, e_none_mesh.false_shadow, e_none_mesh.n,
            e_none_splat.mae, e_none_splat.missed, e_none_splat.false_shadow, e_none_splat.n,
            e_ao_mesh.mae, e_ao_mesh.missed, e_ao_mesh.false_shadow, e_ao_mesh.n,
            e_ao_splat.mae, e_ao_splat.missed, e_ao_splat.false_shadow, e_ao_splat.n,
            e_ct_mesh.mae, e_ct_mesh.missed, e_ct_mesh.false_shadow, e_ct_mesh.n,
            e_ct_splat.mae, e_ct_splat.missed, e_ct_splat.false_shadow, e_ct_splat.n,
            e_ct_mo_splat.mae, e_ct_mo_splat.missed, e_ct_mo_splat.false_shadow, e_ct_mo_splat.n
        ),
    )?;

    Ok(())
}

fn max_channel_diff(a: &Img, b: &Img) -> u8 {
    a.rgb
        .iter()
        .zip(b.rgb.iter())
        .map(|(x, y)| (*x as i16 - *y as i16).unsigned_abs() as u8)
        .max()
        .unwrap_or(0)
}

/// 每颗高斯记录的字节数（μ 12 + Σ⁻¹ 36 + 颜色 12 + opacity 4）
const RECORD_BYTES: f64 = 64.0;
/// tile 桶里存的是索引，不是记录
const INDEX_BYTES: f64 = 4.0;

struct Bench {
    ref_ms: f64,
    tiled_ms: f64,
    st: depth_contract::tiled::TileStats,
    diff: f64,
    maxd: u8,
    img: Img,
    ref_img: Img,
}

fn bench(scene: &depth_contract::scene::Scene, cam: &depth_contract::scene::Camera, opts: TileOpts, reps: usize) -> Bench {
    let mut ref_ms = f64::MAX;
    let mut ref_img: Option<Img> = None;
    for _ in 0..reps {
        let t = Instant::now();
        let r = render(scene, cam, Mode::Clip, LAMBDA);
        ref_ms = ref_ms.min(t.elapsed().as_secs_f64() * 1000.0);
        if ref_img.is_none() {
            ref_img = Some(Img { w: r.img.w, h: r.img.h, rgb: r.img.rgb.clone() });
        }
    }

    let mut best: Option<(Img, depth_contract::tiled::TileStats)> = None;
    let mut best_ms = f64::MAX;
    for _ in 0..reps {
        let (r, st) = render_tiled_with(scene, cam, LAMBDA, opts);
        let ms = st.total_us as f64 / 1000.0;
        if ms < best_ms {
            best_ms = ms;
            best = Some((r.img, st));
        }
    }
    let (img, st) = best.expect("空结果");
    let ref_img = ref_img.expect("空参考");
    Bench {
        ref_ms,
        tiled_ms: best_ms,
        diff: l1(&img, &ref_img) as f64,
        maxd: max_channel_diff(&img, &ref_img),
        st,
        img,
        ref_img,
    }
}

fn perf_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    let bed = testbed_scene();
    let stress = occluder_scene();

    println!();
    println!("=== tile 化 + 早期剔除（Clip 的生产形态，纯 CPU 单线程，取最好一次）===");
    println!(
        "{:<8} {:>10} {:>4} {:>8} {:>8} {:>7} {:>10} {:>8} {:>7} {:>7}",
        "场景", "分辨率", "tile", "ref ms", "tile ms", "加速", "像素求值", "erf 占比", "剔除率", "混合对"
    );

    let mut csv = String::from(
        "scene,w,h,tile_px,variant,ref_ms,tiled_ms,speedup,l1_vs_ref,max_diff,pairs,pairs_culled,pairs_cheap,pairs_mixed,cull_ratio,pixel_evals,erf_calls,index_mb,record_mb,raster_us,prep_us,tile_us\n",
    );

    let cases: [(&str, &depth_contract::scene::Scene, usize, usize, usize); 4] = [
        ("testbed", &bed, 720, 400, 2),
        ("testbed", &bed, 1280, 720, 2),
        ("stress", &stress, 1280, 720, 2),
        ("stress", &stress, 1920, 1080, 1),
    ];

    for (name, scene, w, h, reps) in cases {
        let cam = if name == "stress" {
            occluder_camera(w, h)
        } else {
            orbit_camera(20.0, w, h)
        };
        let b = bench(
            scene,
            &cam,
            TileOpts { tile_px: 16, ..Default::default() },
            reps,
        );
        let st = &b.st;

        println!(
            "{:<8} {:>5}×{:<4} {:>4} {:>8.1} {:>8.1} {:>6.2}× {:>10} {:>7.1}% {:>6.1}% {:>7}",
            name,
            w,
            h,
            16,
            b.ref_ms,
            b.tiled_ms,
            b.ref_ms / b.tiled_ms.max(1e-9),
            st.pixel_evals,
            100.0 * st.erf_calls as f64 / st.pixel_evals.max(1) as f64,
            st.cull_ratio() * 100.0,
            st.pairs_mixed
        );

        csv.push_str(&format!(
            "{},{},{},{},{},{:.1},{:.1},{:.2},{:.4},{},{},{},{},{},{:.4},{},{},{:.2},{:.2},{},{},{}\n",
            name, w, h, 16, "full",
            b.ref_ms, b.tiled_ms, b.ref_ms / b.tiled_ms.max(1e-9),
            b.diff, b.maxd,
            st.pairs, st.pairs_culled, st.pairs_cheap, st.pairs_mixed,
            st.cull_ratio(), st.pixel_evals, st.erf_calls,
            st.pairs as f64 * INDEX_BYTES / 1e6,
            st.pairs as f64 * RECORD_BYTES / 1e6,
            st.raster_us, st.prep_us, st.tile_us
        ));

        if name == "stress" && w == 1280 {
            write_rgb(&out_dir.join("stress_ref.png"), w, h, &b.ref_img.rgb)?;
            write_rgb(&out_dir.join("stress_tiled.png"), w, h, &b.img.rgb)?;

            // 剔除热力图：每个 tile 一格，越绿剔除越多
            let cell = 8usize;
            let cols = w.div_ceil(16);
            let rows_ = h.div_ceil(16);
            let (hw, hh) = (cols * cell, rows_ * cell);
            let mut hrgb = vec![0u8; hw * hh * 3];
            for ty in 0..rows_ {
                for tx in 0..cols {
                    let v = st.tile_cull[ty * cols + tx];
                    let c = [
                        (46.0 + 20.0 * v) as u8,
                        (48.0 + 200.0 * v) as u8,
                        (60.0 + 40.0 * v) as u8,
                    ];
                    for dy in 0..cell {
                        for dx in 0..cell {
                            let p = ((ty * cell + dy) * hw + tx * cell + dx) * 3;
                            hrgb[p] = c[0];
                            hrgb[p + 1] = c[1];
                            hrgb[p + 2] = c[2];
                        }
                    }
                }
            }
            write_rgb(&out_dir.join("cull_heat.png"), hw, hh, &hrgb)?;
        }
    }

    // --- 消融：收益到底来自"数学重写"还是"剔除" ---
    println!();
    println!("=== 消融（1280×720，把剔除/免 erf 分别关掉）===");
    println!(
        "{:<8} {:<14} {:>8} {:>8} {:>7} {:>8}",
        "场景", "变体", "tile ms", "vs ref", "剔除率", "erf 占比"
    );
    let abl: [(&str, &depth_contract::scene::Scene, usize, usize); 2] =
        [("testbed", &bed, 1280, 720), ("stress", &stress, 1280, 720)];

    for (name, scene, w, h) in abl {
        let cam = if name == "stress" {
            occluder_camera(w, h)
        } else {
            orbit_camera(20.0, w, h)
        };
        for (variant, opts) in [
            ("full", TileOpts { tile_px: 16, cull: true, fast: true }),
            ("no-cull", TileOpts { tile_px: 16, cull: false, fast: true }),
            ("no-fast", TileOpts { tile_px: 16, cull: true, fast: false }),
            ("plain", TileOpts { tile_px: 16, cull: false, fast: false }),
        ] {
            let b = bench(scene, &cam, opts, 1);
            println!(
                "{:<8} {:<14} {:>8.1} {:>7.2}× {:>7.1}% {:>7.1}%",
                name,
                variant,
                b.tiled_ms,
                b.ref_ms / b.tiled_ms.max(1e-9),
                b.st.cull_ratio() * 100.0,
                100.0 * b.st.erf_calls as f64 / b.st.pixel_evals.max(1) as f64
            );
            csv.push_str(&format!(
                "{},{},{},{},{},{:.1},{:.1},{:.2},{:.4},{},{},{},{},{},{:.4},{},{},{:.2},{:.2},{},{},{}\n",
                name, w, h, 16, variant,
                b.ref_ms, b.tiled_ms, b.ref_ms / b.tiled_ms.max(1e-9),
                b.diff, b.maxd,
                b.st.pairs, b.st.pairs_culled, b.st.pairs_cheap, b.st.pairs_mixed,
                b.st.cull_ratio(), b.st.pixel_evals, b.st.erf_calls,
                b.st.pairs as f64 * INDEX_BYTES / 1e6,
                b.st.pairs as f64 * RECORD_BYTES / 1e6,
                b.st.raster_us, b.st.prep_us, b.st.tile_us
            ));
        }
    }

    // --- 分阶段 + 带宽（压力场景 1280×720）---
    let cam = occluder_camera(1280, 720);
    let (_, st) = render_tiled(&stress, &cam, LAMBDA, 16);
    println!();
    println!(
        "分阶段（stress 1280×720, tile=16）：raster {:.2} ms / 分桶+排序 {:.2} ms / tile 循环 {:.2} ms",
        st.raster_us as f64 / 1000.0,
        st.prep_us as f64 / 1000.0,
        st.tile_us as f64 / 1000.0
    );
    println!(
        "带宽：索引 {:.2} MB（{} 对 × 4 B）+ 高斯记录 {:.2} MB（× 64 B）+ 像素缓冲 {:.2} MB",
        st.pairs as f64 * INDEX_BYTES / 1e6,
        st.pairs,
        st.pairs as f64 * RECORD_BYTES / 1e6,
        st.buffer_bytes as f64 / 1e6
    );
    println!(
        "对比逐 splat 版：记录只读一遍 = {:.2} MB，但每像素都要 normalize + erf",
        scene_splats(&stress) as f64 * RECORD_BYTES / 1e6
    );

    std::fs::write(out_dir.join("perf.csv"), csv)?;

    // 差值图（诊断用）：带剔除 vs 不带剔除，放大 6 倍
    {
        let cam = occluder_camera(1280, 720);
        let (a, _) = render_tiled_with(&stress, &cam, LAMBDA, TileOpts { tile_px: 16, cull: true, fast: true });
        let (b, _) = render_tiled_with(&stress, &cam, LAMBDA, TileOpts { tile_px: 16, cull: false, fast: false });
        let mut d = vec![0u8; 1280 * 720 * 3];
        for i in 0..d.len() {
            let v = (a.img.rgb[i] as i16 - b.img.rgb[i] as i16).unsigned_abs();
            d[i] = (v * 6).min(255) as u8;
        }
        write_rgb(&out_dir.join("diff_cull.png"), 1280, 720, &d)?;
    }

    Ok(())
}

fn scene_splats(s: &depth_contract::scene::Scene) -> usize {
    s.splats.len()
}

/// 环境光这一格：同一个解析环境，四种表达，量它们离真值多远。
fn ibl_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::ibl as I;
    use depth_contract::ibl::Metal;

    const RES: usize = 64;
    const PROBE: [f32; 3] = [0.0, 1.2, 0.0]; // 探测点：贴着盒子顶部
    const RADIUS: f32 = 20.0;
    const COUNT: usize = 12000;
    const NSAMP: usize = 96;

    println!("\n===== 环境光：cubemap 捕获 + SH9 =====");

    let probe = I::v3(PROBE[0], PROBE[1], PROBE[2]);
    let scene = I::env_scene(probe, RADIUS, COUNT, true);

    // ---- 捕获
    let mut lines: Vec<String> = Vec::new();
    let (cube, cap_ms) = I::capture(&scene, probe, RES);
    let qr = cube.quad_ratio();
    println!(
        "捕获 {} 颗高斯 → 6×{}² 立方图，{:.1} ms；立体角归一 {:.4}，峰值辐亮度 {:.2}",
        COUNT, RES, cap_ms, qr, cube.max_radiance()
    );
    lines.push(format!("capture,高斯数,{}", COUNT));
    lines.push(format!("capture,耗时_ms,{:.1}", cap_ms));
    lines.push(format!("capture,立体角归一,{:.5}", qr));
    lines.push(format!("capture,峰值辐亮度,{:.3}", cube.max_radiance()));

    let sh = I::sh_project(&cube);
    let mean_l = I::mean_radiance(&cube);

    // 六面自检：每个面的均值 + 最亮像素离太阳多远（太阳该只出现在 3 个面的边缘）
    {
        println!("  六面自检（太阳方向是 {:.2},{:.2},{:.2}）", I::sun_dir().x, I::sun_dir().y, I::sun_dir().z);
        println!("  面     均值    最亮像素到太阳夹角");
        for f in 0..6 {
            let mut m = 0.0f32;
            let mut best = 0.0f32;
            let mut bd = I::v3(0.0, 1.0, 0.0);
            for y in 0..cube.res {
                for x in 0..cube.res {
                    let c = depth_contract::gi::luma(cube.faces[f][y * cube.res + x]);
                    m += c;
                    if c > best {
                        best = c;
                        bd = I::dir_of(f, x, y, cube.res);
                    }
                }
            }
            m /= (cube.res * cube.res) as f32;
            let ang = bd.dot(I::sun_dir()).clamp(-1.0, 1.0).acos().to_degrees();
            println!("  {}  {:>7.3}   {:>5.0}°", I::FACE_NAMES[f], m, ang);
        }
    }

    // 固定的法线集 + 一次性真值：后面四张表共用，省掉 3/4 的暴力积分，
    // 也让"同一组法线"的横向对比真正可比。
    let mut rng0 = depth_contract::scene::Rng(0x2024);
    let normals: Vec<depth_contract::math::Vec3> =
        (0..NSAMP).map(|_| random_dir(&mut rng0)).collect();
    let truths: Vec<depth_contract::math::Vec3> = normals
        .iter()
        .map(|n| I::irradiance_brute(*n, 2048, 0xA5A5))
        .collect();

    // ---- 分辨率 → 两种误差（捕获上限 vs 截断上限）
    println!("\n-- 捕获分辨率够不够（vs 解析真值，{} 个法线）", NSAMP);
    println!("  res   黑像素%  太阳像素   直接捕获 SH9%   4×超采样降采样%");
    let mut res_lines: Vec<String> = Vec::new();
    let mut fine_cube = cube.clone();
    for r in [16usize, 32, 64, 128] {
        let (c, _ms) = I::capture(&scene, probe, r);
        let s = I::sh_project(&c);
        let mut e_cube = 0.0f64;
        let mut e_sh = 0.0f64;
        for (k, n) in normals.iter().enumerate() {
            e_cube += I::rel_err(I::irradiance_cube(&c, *n), truths[k]) as f64;
            e_sh += I::rel_err(I::irradiance_sh(&s, *n, 2), truths[k]) as f64;
        }
        let mc = e_cube / NSAMP as f64 * 100.0;
        let ms = e_sh / NSAMP as f64 * 100.0;
        let holes = I::hole_ratio(&c) * 100.0;
        let sunpx = I::sun_pixels(&c);
        // 同一份 128² 捕获，盒式降到 r —— "超采样再降"和"直接低分辨率捕"是两件事
        let down = if cube.res >= r {
            let d = cube.downsample(r);
            state_err(&d, &normals, &truths)
        } else {
            -1.0
        };
        if down >= 0.0 {
            println!(
                "  {:>4}   {:>7.1}   {:>8}   {:>9.2}   {:>13.2}",
                r, holes, sunpx, ms, down
            );
        } else {
            println!("  {:>4}   {:>7.1}   {:>8}   {:>9.2}   {:>13}", r, holes, sunpx, ms, "-");
        }
        res_lines.push(format!("res,{},{:.3},{:.3},{:.3},{},{:.3}", r, mc, ms, holes, sunpx, down.max(0.0)));
        if r == RES {
            fine_cube = c;
        }
    }
    lines.extend(res_lines);

    // ---- 太阳该不该塞进探针
    // 太阳盘只有 3.6°：在 16² 立方图里占 1.5 个像素，任何"积分"都会抖。
    // 把它拿掉（当成一盏平行光，本来就该是平行光），同一套法线的误差应该塌到
    // 只由"壳 + 天空渐变"决定。这是这一格最该带走的一条。
    println!("\n-- 太阳在探针里 vs 不在（真值各自用同一套环境算）");
    println!("  res   有太阳%   无太阳%   太阳像素");
    let truths_ns: Vec<depth_contract::math::Vec3> = normals
        .iter()
        .map(|n| I::irradiance_brute_fn(I::env_radiance_nosun, *n, 2048, 0xA5A5))
        .collect();
    let mut nosun_lines: Vec<String> = Vec::new();
    for r in [16usize, 32, 64] {
        let with = state_err(&I::capture(&scene, probe, r).0, &normals, &truths);
        let sc = I::env_scene(probe, RADIUS, COUNT, false);
        let c2 = I::capture(&sc, probe, r).0;
        let without = state_err(&c2, &normals, &truths_ns);
        let sunpx = I::sun_pixels(&c2);
        println!("  {:>4}   {:>7.2}   {:>8.2}   {:>8}", r, with, without, sunpx);
        nosun_lines.push(format!("nosun,{},{:.3},{:.3}", r, with, without));
    }
    lines.extend(nosun_lines);

    // ---- 壳本身够不够密
    // 这一项决定的是"再加阶数/再加分辨率到底有没有意义"：如果地板是壳的采样噪声，
    // 那 SH9 提到 SH16、立方图提到 512² 都只是把误差从 3.1% 推到 3.9%，白费。
    println!("\n-- 壳的密度（res={}，同一组法线）。壳的误差是地板", RES);
    for cnt in [6000usize, 12000, 24000, 48000] {
        let sc = I::env_scene(probe, RADIUS, cnt, true);
        let (c, ms) = I::capture(&sc, probe, RES);
        let s = I::sh_project(&c);
        let mut e = 0.0f64;
        let mut es = 0.0f64;
        for (k, n) in normals.iter().enumerate() {
            e += I::rel_err(I::irradiance_cube(&c, *n), truths[k]) as f64;
            es += I::rel_err(I::irradiance_sh(&s, *n, 2), truths[k]) as f64;
        }
        println!(
            "  {:>6} 颗  黑像素 {:>5.1}%   cube {:>5.2}%   sh9 {:>5.2}%   {:.0} ms",
            cnt,
            I::hole_ratio(&c) * 100.0,
            e / NSAMP as f64 * 100.0,
            es / NSAMP as f64 * 100.0,
            ms
        );
        lines.push(format!("shell,{},0,{:.3},{:.3}", cnt, e / NSAMP as f64 * 100.0, es / NSAMP as f64 * 100.0));
    }

    // ---- 带宽消融：DC / l≤1 / l≤2 + 立方图直接积分
    println!("\n-- 球谐带宽消融（同一组 {} 个法线）", NSAMP);
    let mut errs: [Vec<f32>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let mut e_cube_v: Vec<f32> = Vec::new();
    for (k, n) in normals.iter().enumerate() {
        for b in 0..3 {
            errs[b].push(I::rel_err(I::irradiance_sh(&sh, *n, b), truths[k]));
        }
        e_cube_v.push(I::rel_err(I::irradiance_cube(&fine_cube, *n), truths[k]));
    }
    let names = ["DC(常量)", "l≤1 (4)", "l≤2 (9)"];
    for b in 0..3 {
        let (m, p95) = mean_p95(&mut errs[b]);
        println!("  {:>10}  mean {:>6.2}%   p95 {:>6.2}%", names[b], m * 100.0, p95 * 100.0);
        lines.push(format!("band,{},{:.4},{:.4}", names[b], m, p95));
    }
    let (mc, pc) = mean_p95(&mut e_cube_v);
    println!("  {:>10}  mean {:>6.2}%   p95 {:>6.2}%  ← 捕获分辨率的上限（无截断）", "cube直接积分", mc * 100.0, pc * 100.0);
    lines.push(format!("band,cube直接积分,{:.4},{:.4}", mc, pc));

    // 自检：DC 应该正好等于 π·L̄（各向同性常量）
    let e_dc = I::irradiance_sh(&sh, I::v3(0.0, 1.0, 0.0), 0);
    println!(
        "  自检 DC = π·L̄ ?  {:?}  vs  {:?}   相对差 {:.4}%",
        e_dc,
        mean_l * std::f32::consts::PI,
        ((e_dc - mean_l * std::f32::consts::PI).length() / (mean_l * std::f32::consts::PI).length()) * 100.0
    );

    // ---- 关键方向表：常量环境到底错在哪
    println!("\n-- 具体法线（E 单位：辐照度；err 相对解析真值）");
    println!("  {:<18} {:>8} {:>8} {:>8} {:>9} {:>10}", "法线", "E_gt", "E_sh9", "E_DC", "err(sh)%", "err(DC)%");
    let keys: [(&str, [f32; 3]); 7] = [
        ("地面朝上 +y", [0.0, 1.0, 0.0]),
        ("天花板 -y", [0.0, -1.0, 0.0]),
        ("背光面 +x", [1.0, 0.0, 0.0]),
        ("墙侧 -x", [-1.0, 0.0, 0.0]),
        ("朝向太阳", [-0.40, 0.85, 0.35]),
        ("背太阳", [0.40, -0.85, -0.35]),
        ("斜上 45°", [0.6, 0.7, 0.2]),
    ];
    for (nm, arr) in keys {
        let n = I::v3(arr[0], arr[1], arr[2]);
        let gt = I::irradiance_brute(n, 4096, 0xBEEF);
        let es = I::irradiance_sh(&sh, n, 2);
        let ed = I::irradiance_sh(&sh, n, 0);
        let rs = I::rel_err(es, gt) * 100.0;
        let rd = I::rel_err(ed, gt) * 100.0;
        println!(
            "  {:<18} {:>8.3} {:>8.3} {:>8.3} {:>9.1} {:>10.1}",
            nm,
            depth_contract::gi::luma(gt),
            depth_contract::gi::luma(es),
            depth_contract::gi::luma(ed),
            rs,
            rd
        );
        lines.push(format!("keydir,{},{:.4},{:.4},{:.4},{:.2},{:.2}", nm, depth_contract::gi::luma(gt), depth_contract::gi::luma(es), depth_contract::gi::luma(ed), rs, rd));
    }

    // ---- 同一组系数，当辐照度用 vs 当辐射亮度用
    let sd = I::sun_dir();
    let l_true = I::env_radiance(sd);
    let l_sh = I::radiance_sh(&sh, sd, 2);
    let l_sh1 = I::radiance_sh(&sh, sd, 1);
    let e_true_sun = I::irradiance_brute(sd, 4096, 0xBEEF);
    let e_sh_sun = I::irradiance_sh(&sh, sd, 2);
    println!("\n-- 同一组 9 个系数，两种用法");
    println!(
        "  太阳方向 辐照度: 真值 {:.3} / SH9 {:.3} → 误差 {:.1}%   ✓ 能干这个",
        depth_contract::gi::luma(e_true_sun),
        depth_contract::gi::luma(e_sh_sun),
        I::rel_err(e_sh_sun, e_true_sun) * 100.0
    );
    println!(
        "  太阳方向 辐亮度: 真值 {:.2} / SH9 {:.2} / l≤1 {:.2} → 误差 {:.1}%   ✗ 干不了这个",
        depth_contract::gi::luma(l_true),
        depth_contract::gi::luma(l_sh),
        depth_contract::gi::luma(l_sh1),
        I::rel_err(l_sh, l_true) * 100.0
    );
    lines.push(format!("dual,irr_err_pct,{:.3}", I::rel_err(e_sh_sun, e_true_sun) * 100.0));
    lines.push(format!("dual,rad_err_pct,{:.3}", I::rel_err(l_sh, l_true) * 100.0));

    // ---- 金属球：4 roughness × 4 方法
    const BS: usize = 96;
    const ROUGH: [f32; 4] = [0.02, 0.15, 0.40, 0.80];
    let mips = cube.mips();
    println!("\n-- 金属球（只有反射项，F0={:.2}）。mean/std 就是 看着像不像一块塑料", I::F0);
    println!("  {:<6} {:>10} {:>10} {:>10} {:>10}", "rough", "Env(真值)", "Mip(正确)", "SH9(错)", "Flat(现状)");
    let mut ball_rows: Vec<String> = Vec::new();
    let mut rows_img: Vec<Vec<u8>> = Vec::new();
    for row in [Metal::Env, Metal::Mip, Metal::Sh, Metal::Flat] {
        let mut panels: Vec<Vec<u8>> = Vec::new();
        for r in ROUGH {
            let img = I::ball(&sh, &mips, row, r, BS);
            let mut rgb = vec![0u8; BS * BS * 3];
            for i in 0..BS * BS {
                depth_contract::gi::tonemap(img[i], 1.6, &mut rgb, i);
            }
            panels.push(rgb);
        }
        // 每行 4 个球要先横向拼（带 3px 间隔），拼完宽度才是 4×BS+3×3
        let refs: Vec<&[u8]> = panels.iter().map(|p| p.as_slice()).collect();
        let (_rw, _rh, line) = depth_contract::png::hstack(BS, BS, &refs, 3, [18, 18, 18]);
        rows_img.push(line);
    }
    for r in ROUGH.iter() {
        let mut cells = [0.0f32; 4];
        let mut stds = [0.0f32; 4];
        for (ri, row) in [Metal::Env, Metal::Mip, Metal::Sh, Metal::Flat].iter().enumerate() {
            let img = I::ball(&sh, &mips, *row, *r, BS);
            let (m, s, _pk) = I::ball_stats(&img, BS);
            cells[ri] = m;
            stds[ri] = s;
        }
        println!(
            "  {:<6} {:>5.2}/{:<4.2} {:>5.2}/{:<4.2} {:>5.2}/{:<4.2} {:>5.2}/{:<4.2}",
            r, cells[0], stds[0], cells[1], stds[1], cells[2], stds[2], cells[3], stds[3]
        );
        ball_rows.push(format!(
            "ball,{:.2},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4}",
            r, cells[0], stds[0], cells[1], stds[1], cells[2], stds[2], cells[3], stds[3]
        ));
    }
    // 镜面那一列的误差（只有这一列 mip≈真值，其它列 mip 是方框模糊，不可比）
    let gt0 = I::ball(&sh, &mips, Metal::Env, ROUGH[0], BS);
    let (_, _, pk_env) = I::ball_stats(&gt0, BS);
    println!("  镜面(rough 0.02) 峰值亮度 Env {:.2}", pk_env);
    for (nm, m) in [("Mip", Metal::Mip), ("SH9", Metal::Sh), ("Flat", Metal::Flat)] {
        let img = I::ball(&sh, &mips, m, ROUGH[0], BS);
        let (_, _, pk) = I::ball_stats(&img, BS);
        let mut e = 0.0f32;
        let mut n = 0.0f32;
        for p in 0..BS * BS {
            if gt0[p].length() > 0.0 {
                e += I::rel_err(img[p], gt0[p]);
                n += 1.0;
            }
        }
        println!(
            "  镜面(rough 0.02) {:<5} 峰值 {:.2}（高光保留 {:.0}%）  与真值平均相对误差 {:.1}%",
            nm,
            pk,
            pk / pk_env * 100.0,
            e / n * 100.0
        );
        lines.push(format!("mirror_err,{},{:.3},{:.4}", nm, (e / n * 100.0) as f64, pk));
    }
    lines.extend(ball_rows);

    // ---- 出图（放大到肉眼/多模态都能看清的尺寸；最近邻，不插值，免得看着比实际好）
    // ① 六面立方图（按 +x -x +y -y +z -z 排）
    let fs = cube.res;
    let mut cube_rgb = vec![0u8; fs * fs * 3 * 6];
    for face in 0..6 {
        for i in 0..fs * fs {
            let c = cube.faces[face][i];
            depth_contract::gi::tonemap(c, 0.55, &mut cube_rgb, face * fs * fs + i);
        }
    }
    let (cw, ch, cimg) = upscale(fs * 6, fs, &cube_rgb, 4);
    write_rgb(&out_dir.join("ibl_cube.png"), cw, ch, &cimg)?;

    // ② 辐照度的经纬图：真值 | SH9 | DC
    // 三块共用同一个**线性**色阶（按真值均值归一），否则 Reinhard 会把它压成三块灰，
    // "常量在哪块更亮"反而看不出来。
    const LW: usize = 120;
    const LH: usize = 60;
    let mut emean = 0.0f32;
    for j in 0..LH {
        for i in 0..LW {
            let n = I::latlong_dir(i, j, LW, LH);
            emean += depth_contract::gi::luma(I::irradiance_brute(n, 512, 0x1234));
        }
    }
    emean /= (LW * LH) as f32;
    // 色阶：E/Ē ∈ [0.45, 1.65] 映射到 [0,1]，保留色相（暖地面/冷天光）
    let tint = |c: depth_contract::math::Vec3| -> [u8; 3] {
        let l = depth_contract::gi::luma(c);
        let t = ((l / emean - 0.45) / 1.20).clamp(0.0, 1.0).powf(1.0 / 1.6);
        let k = if l > 1e-5 { t / l } else { 0.0 };
        let f = |x: f32| ((x * k).clamp(0.0, 1.0) * 255.0) as u8;
        [f(c.x), f(c.y), f(c.z)]
    };
    let mut panels: Vec<Vec<u8>> = Vec::new();
    for which in 0..3 {
        let mut p = vec![0u8; LW * LH * 3];
        for j in 0..LH {
            for i in 0..LW {
                let n = I::latlong_dir(i, j, LW, LH);
                let c = match which {
                    0 => I::irradiance_brute(n, 512, 0x1234),
                    1 => I::irradiance_sh(&sh, n, 2),
                    _ => I::irradiance_sh(&sh, n, 0),
                };
                let rgb = tint(c);
                let o = (j * LW + i) * 3;
                p[o] = rgb[0];
                p[o + 1] = rgb[1];
                p[o + 2] = rgb[2];
            }
        }
        panels.push(p);
    }
    let refs: Vec<&[u8]> = panels.iter().map(|p| p.as_slice()).collect();
    let (sw, sh_, strip) = depth_contract::png::hstack(LW, LH, &refs, 3, [20, 20, 20]);
    let (zw, zh, zimg) = upscale(sw, sh_, &strip, 4);
    write_rgb(&out_dir.join("ibl_latlong.png"), zw, zh, &zimg)?;

    // ③ 金属球矩阵：4 行（Env/Mip/SH9/Flat）× 4 列（roughness）
    let brefs: Vec<&[u8]> = rows_img.iter().map(|p| p.as_slice()).collect();
    let grid_w = BS * 4 + 3 * 3;
    let (vw, vh, vimg) = depth_contract::png::vstack(grid_w, &brefs, BS, 3, [18, 18, 18]);
    let _ = (vw, vh);
    let (bw, bh, bimg) = upscale(grid_w, BS * 4 + 3 * 3, &vimg, 2);
    write_rgb(&out_dir.join("ibl_balls.png"), bw, bh, &bimg)?;

    lines.insert(0, "block,name,v1,v2,v3,v4,v5,v6,v7".to_string());
    std::fs::write(out_dir.join("ibl.csv"), lines.join("\n") + "\n")?;

    println!("\n产物：ibl_cube.png / ibl_latlong.png / ibl_balls.png / ibl.csv");
    Ok(())
}

/// 最近邻放大（只为了看得清，不引入插值假象）
fn upscale(w: usize, h: usize, src: &[u8], f: usize) -> (usize, usize, Vec<u8>) {
    let nw = w * f;
    let nh = h * f;
    let mut out = vec![0u8; nw * nh * 3];
    for y in 0..nh {
        let sy = (y / f).min(h - 1);
        for x in 0..nw {
            let sx = (x / f).min(w - 1);
            let si = (sy * w + sx) * 3;
            let di = (y * nw + x) * 3;
            out[di] = src[si];
            out[di + 1] = src[si + 1];
            out[di + 2] = src[si + 2];
        }
    }
    (nw, nh, out)
}

/// 探针这一格：一个点上的图，贴到别处就不对了。
fn probe_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::luma;
    use depth_contract::ibl as I;
    use depth_contract::ibl::Metal;
    use depth_contract::probe::{self as P, Variant};

    const RES: usize = 96;
    const GRES: usize = 96;
    const BS: usize = 96;
    const NPTS: usize = 24;

    println!("\n===== 探针：位置、自身几何的身份、插值 =====");

    let env = I::env_scene(I::v3(0.0, 1.0, 0.0), 20.0, 12000, true);
    let room = P::room();
    let mut lines: Vec<String> = Vec::new();
    lines.push("block,name,v1,v2,v3,v4,v5".to_string());

    // ---- ① 自身几何以什么身份进探针（探针贴着接收点，先排除视差）
    println!(
        "\n-- 自身几何的身份（探针就在接收点旁，{}²，壳 12000；量的是\"该不该出现在图里\"）",
        RES
    );
    println!("  接收点        真值     cube(无截断)  Hide      Black     Lit   | err Hide / Black / Lit %");
    let recv: [(&str, [f32; 3], [f32; 3]); 4] = [
        ("檐下地面", [0.0, 0.02, 0.0], [0.0, 1.0, 0.0]),
        ("檐外地面", [3.2, 0.02, 0.0], [0.0, 1.0, 0.0]),
        ("雨棚顶面", [0.0, 2.22, 0.0], [0.0, 1.0, 0.0]),
        ("雨棚底面", [0.0, 1.98, 0.0], [0.0, -1.0, 0.0]),
    ];
    for (nm, pp, nn) in recv {
        let p = I::v3(pp[0], pp[1], pp[2]);
        let n = I::v3(nn[0], nn[1], nn[2]);
        let gt = P::irradiance_occl(p, n, &room.occl, 2048, 0xC0FFEE);
        let mut es = [0.0f32; 3];
        let mut errs = [0.0f32; 3];
        let mut ecube = 0.0f32;
        for (vi, var) in [Variant::Hide, Variant::Black, Variant::Lit].iter().enumerate() {
            let c = P::capture_at(&env, &room.tris, p, RES, *var);
            let sh = I::sh_project(&c);
            let e = I::irradiance_sh(&sh, n, 2);
            es[vi] = luma(e);
            errs[vi] = I::rel_err(e, gt) * 100.0;
            if *var == Variant::Black {
                // 同一张图直接积分（不截断）：把"SH 截断"和"捕获"分开
                ecube = luma(I::irradiance_cube(&c, n));
            }
        }
        println!(
            "  {:<12} {:>7.3} {:>11.3} {:>8.3} {:>9.3} {:>8.3}  | {:>6.1} / {:>5.1} / {:>5.1}",
            nm, luma(gt), ecube, es[0], es[1], es[2], errs[0], errs[1], errs[2]
        );
        lines.push(format!(
            "identity,{},{:.4},{:.4},{:.4},{:.4},{:.4},{:.2},{:.2},{:.2}",
            nm, luma(gt), ecube, es[0], es[1], es[2], errs[0], errs[1], errs[2]
        ));
    }

    // ---- ② 单探针 vs 栅格 vs 每点一个（视差）
    let org = I::v3(-3.0, 0.35, -3.0);
    let cell = I::v3(2.0, 0.7, 2.0);
    let dims = [4usize, 3, 4];
    let grid = P::Grid::build_with_occl(
        &env,
        &room.tris,
        org,
        cell,
        dims,
        GRES,
        Variant::Black,
        &room.occl,
    );
    println!(
        "\n-- 探针栅格 {}×{}×{} = {} 个节点（{}²/节点），构建 {:.2} s",
        dims[0],
        dims[1],
        dims[2],
        dims[0] * dims[1] * dims[2],
        GRES,
        grid.build_ms / 1000.0
    );
    let gc = org + I::v3(cell.x * (dims[0] - 1) as f32, cell.y * (dims[1] - 1) as f32, cell.z * (dims[2] - 1) as f32) * 0.5;
    let single = I::sh_project(&P::capture_at(&env, &room.tris, gc, GRES, Variant::Black));

    let mut e_single: Vec<f32> = Vec::new();
    let mut e_grid: Vec<f32> = Vec::new();
    let mut e_exact: Vec<f32> = Vec::new();
    let mut v_single: Vec<Vec3> = Vec::new();
    let mut v_grid: Vec<Vec3> = Vec::new();
    let mut v_exact: Vec<Vec3> = Vec::new();
    let mut v_cube: Vec<Vec3> = Vec::new();
    let mut v_truth: Vec<Vec3> = Vec::new();
    let mut rng = depth_contract::scene::Rng(0xBEEF);
    let mut tries = 0usize;
    while v_truth.len() < NPTS && tries < NPTS * 40 {
        tries += 1;
        let p = org
            + I::v3(
                rng.f() * cell.x * (dims[0] - 1) as f32,
                rng.f() * cell.y * (dims[1] - 1) as f32,
                rng.f() * cell.z * (dims[2] - 1) as f32,
            );
        // 落在实体内或贴着表面的点没有意义（余弦积分会全被挡，真值≈0，比值爆炸）
        if room.occl.iter().any(|b| P::inside(*b, p, 0.15)) {
            continue;
        }
        let n = random_dir(&mut rng);
        let gt = P::irradiance_occl(p, n, &room.occl, 1024, 0x9E37);
        if luma(gt) < 0.08 {
            continue; // 几乎全被挡的方向，比值没意义
        }
        let c = P::capture_at(&env, &room.tris, p, GRES, Variant::Black);
        let sh = I::sh_project(&c);
        let e_exact_v = I::irradiance_sh(&sh, n, 2);
        v_single.push(I::irradiance_sh(&single, n, 2));
        v_grid.push(grid.at(p, n));
        v_exact.push(e_exact_v);
        v_cube.push(I::irradiance_cube(&c, n));
        v_truth.push(gt);
    }
    println!("  （试了 {} 个点，留下 {} 个不在实体内、真值 > 0.08 的）", tries, v_truth.len());

    // 三档全部换算成"相对同一个参考"。截断（SH9 装不下硬遮挡边）三档共有，
    // 所以"彼此比"能把截断从分母里剔掉，只剩真正的视差/插值误差。
    let mut e_single: Vec<f32> = Vec::new();
    let mut e_grid: Vec<f32> = Vec::new();
    let mut e_exact: Vec<f32> = Vec::new();
    let mut e_par_s: Vec<f32> = Vec::new();
    let mut e_par_g: Vec<f32> = Vec::new();
    for i in 0..v_truth.len() {
        e_single.push(I::rel_err(v_single[i], v_truth[i]));
        e_grid.push(I::rel_err(v_grid[i], v_truth[i]));
        e_exact.push(I::rel_err(v_exact[i], v_truth[i]));
        e_par_s.push(I::rel_err(v_single[i], v_exact[i]));
        e_par_g.push(I::rel_err(v_grid[i], v_exact[i]));
    }
    println!("\n-- {} 个随机点（随机法线），全部 Black 身份", NPTS);
    println!("  口径                                     mean%     p95%");
    for (nm, v) in [
        ("单探针  vs 每点一个（纯视差）", &mut e_par_s),
        ("栅格    vs 每点一个（纯插值）", &mut e_par_g),
    ] {
        let (m, p95) = mean_p95(v);
        println!("  {}    {:>6.1}   {:>6.1}", nm, m * 100.0, p95 * 100.0);
        lines.push(format!("variance,{},{:.2},{:.2}", nm, (m * 100.0) as f64, (p95 * 100.0) as f64));
    }
    println!("  --- 以下四行都对着真值，被同一个捕获分辨率底噪拖住（见下面的收敛表） ---");
    for (nm, v) in [
        ("单探针  vs 真值", &mut e_single),
        ("栅格    vs 真值", &mut e_grid),
        ("每点一个 vs 真值（底噪）", &mut e_exact),
    ] {
        let (m, p95) = mean_p95(v);
        println!("  {}                {:>6.1}   {:>6.1}", nm, m * 100.0, p95 * 100.0);
        lines.push(format!("variance,{},{:.2},{:.2}", nm, (m * 100.0) as f64, (p95 * 100.0) as f64));
    }
    // 同一批点、同一种身份，只是**不截断**：把底噪拆成"截断"和"分辨率"两块
    let mut e_cube: Vec<f32> = Vec::new();
    for i in 0..v_truth.len() {
        e_cube.push(I::rel_err(v_cube[i], v_truth[i]));
    }
    let (mc, p95c) = mean_p95(&mut e_cube);
    println!(
        "  {}        {:>6.1}   {:>6.1}",
        "每点一个的 cube vs 真值",
        mc * 100.0,
        p95c * 100.0
    );
    lines.push(format!("variance,cube_vs_truth,{:.2},{:.2}", (mc * 100.0) as f64, (p95c * 100.0) as f64));

    // ---- ②b 雨棚底面为什么连"不截断的 cube"都对不上：分辨率收敛表 + 拆到 6 个面 + 出图
    let p = I::v3(0.0, 1.98, 0.0);
    let n_down = I::v3(0.0, -1.0, 0.0);

    // 壳密度 × 捕获分辨率，两个点各扫一遍。若 cube 随分辨率收敛到真值，
    // 说明"雨棚底面偏亮"是**采样分辨率**（掠射带只有一两度宽），不是身份也不是 SH9。
    println!("\n-- 分辨率/壳密度收敛（Black 身份，cube 直接积分 vs 真值）");
    println!("  点            壳      res     cube      SH9     真值   cube err / SH9 err %");
    let p2 = I::v3(0.0, 0.02, 0.0);
    let n_up = I::v3(0.0, 1.0, 0.0);
    let gt_down = P::irradiance_occl(p, n_down, &room.occl, 4096, 0xC0FFEE);
    let gt_up = P::irradiance_occl(p2, n_up, &room.occl, 4096, 0xC0FFEE);
    for count in [12000usize, 48000] {
        for res in [64usize, 128] {
            let e = I::env_scene(I::v3(0.0, 1.0, 0.0), 20.0, count, true);
            for (tag, pp, nn, gt) in [
                ("雨棚底面", p, n_down, gt_down),
                ("檐下地面", p2, n_up, gt_up),
            ] {
                let c = P::capture_at(&e, &room.tris, pp, res, Variant::Black);
                let sh = I::sh_project(&c);
                let ec = luma(I::irradiance_cube(&c, nn));
                let es = luma(I::irradiance_sh(&sh, nn, 2));
                println!(
                    "  {:<8} {:>6} {:>5}  {:>7.3}  {:>7.3}  {:>7.3}   {:>6.1} / {:>6.1}",
                    tag,
                    count,
                    res,
                    ec,
                    es,
                    luma(gt),
                    (ec / luma(gt) - 1.0) * 100.0,
                    (es / luma(gt) - 1.0) * 100.0
                );
            }
        }
    }

    println!("\n-- 雨棚底面：捕获的 E 拆到 6 个面（n = -y，res={}，壳 12000）", RES);
    for (var, tag) in [(Variant::Black, "Black"), (Variant::Hide, "Hide")] {
        let c = P::capture_at(&env, &room.tris, p, RES, var);
        let k = 1.0 / c.quad_ratio();
        let res = c.res;
        let mut per = [0.0f32; 6];
        for (f, pf) in per.iter_mut().enumerate() {
            let mut acc = 0.0f32;
            for y in 0..res {
                for x in 0..res {
                    let d = I::dir_of(f, x, y, res);
                    let cos = n_down.dot(d);
                    if cos <= 0.0 {
                        continue;
                    }
                    acc += luma(c.faces[f][y * res + x]) * cos * I::solid_angle(x, y, res);
                }
            }
            *pf = acc * k;
        }
        println!(
            "  {}   +x {:.3}  -x {:.3}  +y {:.3}  -y {:.3}  +z {:.3}  -z {:.3}   合计 {:.3}",
            tag,
            per[0],
            per[1],
            per[2],
            per[3],
            per[4],
            per[5],
            per.iter().sum::<f32>()
        );
        let mut panels: Vec<Vec<u8>> = Vec::new();
        for f in 0..6 {
            let mut rgb = vec![0u8; res * res * 3];
            for i in 0..res * res {
                depth_contract::gi::tonemap(c.faces[f][i], 1.2, &mut rgb, i);
            }
            panels.push(rgb);
        }
        let refs: Vec<&[u8]> = panels.iter().map(|v| v.as_slice()).collect();
        let (cw, ch, cimg) = depth_contract::png::hstack(res, res, &refs, 2, [30, 30, 30]);
        let (cw2, ch2, cimg2) = upscale(cw, ch, &cimg, 2);
        write_rgb(&out_dir.join(format!("probe_canopy_{}.png", tag.to_lowercase())), cw2, ch2, &cimg2)?;
    }

    // ---- ③ mip 的跨面接缝
    let cube = I::capture(&env, I::v3(0.0, 1.0, 0.0), RES).0;
    let sh = I::sh_project(&cube);
    let old_mips = cube.mips();
    let new_mips = cube.mips_seamless();
    println!("\n-- mip 的跨面接缝（12 条棱 × 17 个位置，步长 ±0.6 纹素）");
    println!("  level  res    索引 mip mean/max   守卫环 mip mean/max");
    for lvl in [0usize, 1, 2, 3, 4, 5] {
        let a = if lvl == 0 {
            I::seam_jump(&cube)
        } else {
            I::seam_jump(&old_mips[lvl - 1])
        };
        let b = if lvl == 0 {
            I::seam_jump_pad(&cube.pad())
        } else {
            I::seam_jump_pad(&new_mips[lvl - 1])
        };
        let res = if lvl == 0 { cube.res } else { old_mips[lvl - 1].res };
        println!(
            "  {:>5}  {:>3}²   {:>8.4} / {:<6.4}   {:>8.4} / {:<6.4}",
            lvl, res, a.0, a.1, b.0, b.1
        );
        lines.push(format!("seam,{},{:.4},{:.4},{:.4},{:.4}", lvl, a.0, a.1, b.0, b.1));
    }

    // 金属球：索引 mip 的棱 vs 守卫环 mip
    let mut rows: Vec<Vec<u8>> = Vec::new();
    for which in 0..2 {
        let mut panels: Vec<Vec<u8>> = Vec::new();
        for r in [0.02f32, 0.15, 0.40, 0.80] {
            let img = if which == 0 {
                I::ball(&sh, &old_mips, Metal::Mip, r, BS)
            } else {
                I::ball_pad(&sh, &new_mips, Metal::Mip, r, BS)
            };
            let mut rgb = vec![0u8; BS * BS * 3];
            for i in 0..BS * BS {
                depth_contract::gi::tonemap(img[i], 1.6, &mut rgb, i);
            }
            panels.push(rgb);
        }
        let refs: Vec<&[u8]> = panels.iter().map(|p| p.as_slice()).collect();
        let (_w, _h, line) = depth_contract::png::hstack(BS, BS, &refs, 3, [18, 18, 18]);
        rows.push(line);
    }
    let refs2: Vec<&[u8]> = rows.iter().map(|p| p.as_slice()).collect();
    let gw = BS * 4 + 3 * 3;
    let (_gw2, _gh2, gridimg) = depth_contract::png::vstack(gw, &refs2, BS, 3, [18, 18, 18]);
    let (zw, zh, zimg) = upscale(gw, BS * 2 + 3, &gridimg, 2);
    write_rgb(&out_dir.join("probe_seam.png"), zw, zh, &zimg)?;

    std::fs::write(out_dir.join("probe.csv"), lines.join("\n") + "\n")?;
    println!("\n产物：probe_seam.png / probe.csv");
    Ok(())
}

fn consume_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi, render_gi_env, GiMode, GiScene};
    use depth_contract::ibl as I;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::scene::Scene;

    const CW: usize = 240;
    const CH: usize = 160;
    const SMP: usize = 16;
    const EXPOSURE: f32 = 2.6;

    println!("\n===== 第八格：探针的消费方（把 SH9 接进 gi.rs 的环境项）=====");

    let mut scene = GiScene::corner();
    scene.build_bounce_radiance(8);
    let cam = base_camera(CW, CH);
    let sky = scene.sky;

    // 这一格只量"几何可见性"：环境 = 均匀天空（和 PT 里的 sky 是同一个物理量），
    // 场景自己当黑遮挡体。没有高斯壳、没有太阳 —— 捕获除了像素栅格之外是精确的，
    // 于是所有误差都只能来自"栅格/插值"，归因很清楚。
    let probe_env = Scene { tris: vec![], splats: vec![], bg: sky };
    let boxes: Vec<Aabb> = scene
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }

    let org = I::v3(-1.2, 0.3, -1.2);
    let t0 = Instant::now();
    let mut fine = P::Grid::build(
        &probe_env,
        &tris,
        org,
        I::v3(0.6, 0.6, 0.6),
        [10, 5, 8],
        128,
        Variant::Black,
    );
    let fine_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let t1 = Instant::now();
    let mut coarse = P::Grid::build(
        &probe_env,
        &tris,
        org,
        I::v3(1.2, 1.2, 1.2),
        [5, 3, 4],
        128,
        Variant::Black,
    );
    let coarse_ms = t1.elapsed().as_secs_f64() * 1000.0;
    let single_sh = I::sh_project(&P::capture_at(
        &probe_env,
        &tris,
        I::v3(2.0, 1.2, 2.0),
        128,
        Variant::Black,
    ));
    let nodes = |g: &P::Grid| g.dims[0] * g.dims[1] * g.dims[2];
    println!(
        "\n-- 探针栅格（128²/节点；环境=均匀天空；场景自身=黑遮挡体）\n  细 {} 节点 cell 0.6 m 烘 {:.2} s / 粗 {} 节点 cell 1.2 m 烘 {:.2} s / 单探针 1 个",
        nodes(&fine),
        fine_ms / 1000.0,
        nodes(&coarse),
        coarse_ms / 1000.0
    );

    // 体内节点：最脏的一种错 —— 它自己看四周全黑，SH9≈0，被三线性采到就把 AO 拉黑
    let probe_face = (I::v3(1.01, 1.0, 0.0), I::v3(1.0, 0.0, 0.0));
    let probe_top = (I::v3(0.0, 2.01, 0.0), I::v3(0.0, 1.0, 0.0));
    let err_at = |g: &P::Grid, p: Vec3, n: Vec3| -> f64 {
        let truth = P::irradiance_occl_fn(p, n, &boxes, 4096, 0xA5A5, |_| sky);
        (luma(g.at(p, n)) as f64 - luma(truth) as f64).abs() / luma(truth).max(1e-6) as f64
    };
    let face_before = err_at(&fine, probe_face.0, probe_face.1);
    let top_before = err_at(&fine, probe_top.0, probe_top.1);
    let t2 = Instant::now();
    let fixed_fine = fine.fix_entombed(&tris);
    let fixed_coarse = coarse.fix_entombed(&tris);
    let fix_ms = t2.elapsed().as_secs_f64() * 1000.0;
    let face_after = err_at(&fine, probe_face.0, probe_face.1);
    let top_after = err_at(&fine, probe_top.0, probe_top.1);
    println!(
        "-- 体内节点（6 条轴射线全中）：细 {}/{} 粗 {}/{}；邻域均值修复 {:.3} s（含 2 次射线遍历）",
        fixed_fine,
        nodes(&fine),
        fixed_coarse,
        nodes(&coarse),
        fix_ms / 1000.0
    );
    println!(
        "   方块背光面 环境项误差 {:.0}% → {:.0}%；方块顶面 {:.0}% → {:.0}%",
        face_before * 100.0,
        face_after * 100.0,
        top_before * 100.0,
        top_after * 100.0
    );

    // 环境项本身：真值用 4096 采样 + AABB 遮挡（不含面间反弹，这一格不关心它）
    let pts: [(&str, [f32; 3], [f32; 3]); 6] = [
        ("地面 离方块 0.05 m", [1.05, 0.01, 0.0], [0.0, 1.0, 0.0]),
        ("地面 离方块 0.5 m", [1.50, 0.01, 0.0], [0.0, 1.0, 0.0]),
        ("地面 离方块 2.0 m", [3.00, 0.01, 0.0], [0.0, 1.0, 0.0]),
        ("墙根 0.3 m 高", [4.39, 0.30, 0.0], [-1.0, 0.0, 0.0]),
        ("方块顶面", [0.00, 2.01, 0.0], [0.0, 1.0, 0.0]),
        ("方块背光面", [1.01, 1.00, 0.0], [1.0, 0.0, 0.0]),
    ];
    println!("\n-- 环境项本身（辐照度 E；真值 = 4096 采样 + AABB 遮挡）");
    println!(
        "{:<18} {:>8} {:>8} {:>9} {:>8} {:>8} {:>8} {:>7}",
        "点", "真值", "常量", "精确探针", "栅格0.6", "栅格1.2", "单探针", "AO系数"
    );
    let mut lines: Vec<String> = Vec::new();
    let mut worst_const = 0.0f64;
    let mut worst_fine = 0.0f64;
    let mut worst_coarse = 0.0f64;
    let mut worst_single = 0.0f64;
    for (name, p, n) in pts {
        let p = I::v3(p[0], p[1], p[2]);
        let n = I::v3(n[0], n[1], n[2]);
        let truth = P::irradiance_occl_fn(p, n, &boxes, 4096, 0xA5A5, |_| sky);
        let c_const = depth_contract::gi::env_irradiance(sky, n);
        let exact = I::irradiance_sh(
            &I::sh_project(&P::capture_at(&probe_env, &tris, p, 128, Variant::Black)),
            n,
            2,
        );
        let f = fine.at(p, n);
        let c = coarse.at(p, n);
        let s = I::irradiance_sh(&single_sh, n, 2);
        let lt = luma(truth).max(1e-6) as f64;
        let e_const = (luma(c_const) as f64 - lt).abs() / lt;
        let e_fine = (luma(f) as f64 - lt).abs() / lt;
        let e_coarse = (luma(c) as f64 - lt).abs() / lt;
        let e_single = (luma(s) as f64 - lt).abs() / lt;
        let e_exact = (luma(exact) as f64 - lt).abs() / lt;
        worst_const = worst_const.max(e_const);
        worst_fine = worst_fine.max(e_fine);
        worst_coarse = worst_coarse.max(e_coarse);
        worst_single = worst_single.max(e_single);
        println!(
            "{:<18} {:>8.4} {:>8.4} {:>8.4}({:>3.0}%) {:>7.4}({:>3.0}%) {:>7.4}({:>3.0}%) {:>7.4}({:>3.0}%) {:>6.2}",
            name,
            luma(truth),
            luma(c_const),
            luma(exact),
            e_exact * 100.0,
            luma(f),
            e_fine * 100.0,
            luma(c),
            e_coarse * 100.0,
            luma(s),
            e_single * 100.0,
            lt / (luma(c_const) as f64)
        );
        lines.push(format!(
            "ambient,{},{}",
            name,
            [luma(truth), luma(c_const), luma(exact), luma(f), luma(c), luma(s)]
                .iter()
                .map(|v| format!("{:.5}", v))
                .collect::<Vec<_>>()
                .join(",")
        ));
    }
    println!(
        "  最坏误差：常量 {:.1}% / 栅格0.6 {:.1}% / 栅格1.2 {:.1}% / 单探针 {:.1}%",
        worst_const * 100.0,
        worst_fine * 100.0,
        worst_coarse * 100.0,
        worst_single * 100.0
    );

    // 上屏：把每个环境源塞进 Rad1 的同一个位置
    let t2 = Instant::now();
    let c_const = render_gi(&scene, &cam, GiMode::Rad1, SMP, 1);
    let ms_const = t2.elapsed().as_secs_f64() * 1000.0;
    let t3 = Instant::now();
    // 环境项清零：这样"直射+1 弹射"和"环境"可以分开量，否则永远说不清是谁的锅
    let c_zero = render_gi_env(&scene, &cam, GiMode::Rad1, SMP, 1, &|_, _| I::v3(0.0, 0.0, 0.0));
    let c_single = render_gi_env(&scene, &cam, GiMode::Rad1, SMP, 1, &|_p, n| {
        I::irradiance_sh(&single_sh, n, 2)
    });
    let c_coarse = render_gi_env(&scene, &cam, GiMode::Rad1, SMP, 1, &|p, n| coarse.at(p, n));
    let c_fine = render_gi_env(&scene, &cam, GiMode::Rad1, SMP, 1, &|p, n| fine.at(p, n));
    let ms_probe = t3.elapsed().as_secs_f64() * 1000.0 - ms_const;
    let t4 = Instant::now();
    let pt4 = render_gi(&scene, &cam, GiMode::Pt(4), 128, 1);
    let ms_pt4 = t4.elapsed().as_secs_f64() * 1000.0;

    // 掩码：背光面 = 方块 +x；地面环 = 地面且在方块 2.6 m 内（AO 重灾区）
    let tp = depth_contract::gi::trace_primary(&scene, &cam);
    let wall: Vec<bool> = (0..CW * CH)
        .map(|i| tp.prim[i] == 1 && tp.normal[i].x > 0.9)
        .collect();
    let ring: Vec<bool> = (0..CW * CH)
        .map(|i| tp.prim[i] == 0 && tp.pos[i].x.abs() < 2.6 && tp.pos[i].z.abs() < 2.6)
        .collect();
    let n_wall = wall.iter().filter(|b| **b).count().max(1);
    let n_ring = ring.iter().filter(|b| **b).count().max(1);
    let m = |img: &depth_contract::gi::GiImage, mask: &[bool]| -> f64 {
        let mut a = 0.0f64;
        for i in 0..CW * CH {
            if mask[i] {
                a += luma(img.rgb[i]) as f64;
            }
        }
        a
    };
    let mae = |img: &depth_contract::gi::GiImage, mask: &[bool]| -> f64 {
        let mut a = 0.0f64;
        for i in 0..CW * CH {
            if mask[i] {
                a += (luma(img.rgb[i]) as f64 - luma(pt4.rgb[i]) as f64).abs();
            }
        }
        a
    };
    let w_lum = |img: &depth_contract::gi::GiImage| m(img, &wall) / n_wall as f64;
    let w_lum_pt4 = m(&pt4, &wall) / n_wall as f64;
    let r_lum = |img: &depth_contract::gi::GiImage| m(img, &ring) / n_ring as f64;
    let lum_mask = |img: &depth_contract::gi::GiImage, mask: &[bool], n: usize| m(img, mask) / n as f64;
    let r_lum_pt4 = m(&pt4, &ring) / n_ring as f64;
    let dead = |img: &depth_contract::gi::GiImage| -> f64 {
        let d = (0..CW * CH).filter(|i| luma(img.rgb[*i]) < 0.005).count();
        d as f64 / (CW * CH) as f64
    };

    println!("\n-- 上屏（Rad1 = 直射 + 环境 + 面片 1 弹射；{CW}×{CH}，{SMP} 采样）");
    println!(
        "{:<16} {:>10} {:>7} {:>10} {:>7} {:>9} {:>9} {:>9} {:>7}",
        "环境源", "背光面亮度", "%PT4", "地面环亮度", "%PT4", "MAEvsPT4", "背光面MAE", "地面环MAE", "死黑"
    );
    for (name, img) in [
        ("常量穹顶", &c_const),
        ("单探针", &c_single),
        ("栅格 1.2 m", &c_coarse),
        ("栅格 0.6 m", &c_fine),
    ] {
        println!(
            "{:<16} {:>10.4} {:>6.1}% {:>10.4} {:>6.1}% {:>9.4} {:>9.4} {:>9.4} {:>6.1}%",
            name,
            w_lum(img),
            w_lum(img) / w_lum_pt4 * 100.0,
            r_lum(img),
            r_lum(img) / r_lum_pt4 * 100.0,
            mae(img, &(0..CW * CH).map(|_| true).collect::<Vec<bool>>()) / (CW * CH) as f64,
            mae(img, &wall) / n_wall as f64,
            mae(img, &ring) / n_ring as f64,
            dead(img) * 100.0
        );
        lines.push(format!(
            "full,{},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.1}",
            name,
            w_lum(img),
            r_lum(img),
            w_lum(img) / w_lum_pt4 * 100.0,
            r_lum(img) / r_lum_pt4 * 100.0,
            mae(img, &(0..CW * CH).map(|_| true).collect::<Vec<bool>>()) / (CW * CH) as f64,
            mae(img, &wall) / n_wall as f64,
            mae(img, &ring) / n_ring as f64,
            dead(img) * 100.0
        ));
    }
    println!(
        "  PT4 参照：背光面 {:.4} / 地面环 {:.4}；耗时 常量 {:.0} ms 其余三个 {:.0} ms PT4 {:.0} ms",
        w_lum_pt4, r_lum_pt4, ms_const, ms_probe, ms_pt4
    );
    lines.push(format!("ref,pt4,{:.5},{:.5}", w_lum_pt4, r_lum_pt4));

    // 拆账：环境项到底占多少、少掉的弹射占多少
    //   面 = 直射+1 弹射(无环境) + 环境项 + 缺口(2 阶以上)
    println!("\n-- 拆账（谁在补谁的洞）");
    println!(
        "{:<10} {:>10} {:>12} {:>12} {:>12} {:>10}",
        "区域", "直射+1弹射", "常量环境贡献", "真环境贡献", "缺口(PT4−无环境)", "缺口/真环境"
    );
    for (name, mask, n_mask) in [("背光面", &wall, n_wall), ("地面环", &ring, n_ring)] {
        let base = m(&c_zero, mask) / n_mask as f64;
        let env_const = lum_mask(&c_const, mask, n_mask) - base;
        let env_probe = lum_mask(&c_fine, mask, n_mask) - base;
        let gap = lum_mask(&pt4, mask, n_mask) - base;
        println!(
            "{:<10} {:>10.4} {:>12.4} {:>12.4} {:>15.4} {:>9.1}×",
            name,
            base,
            env_const,
            env_probe,
            gap,
            gap / env_probe.max(1e-6)
        );
        lines.push(format!(
            "split,{},{:.5},{:.5},{:.5},{:.5}",
            name, base, env_const, env_probe, gap
        ));
    }
    // 投影（算术，不是实测）：把 gap 里"真环境"那部分的账补上 2 阶弹射后，
    // 常量会过头多少、探针会落在哪。这一步只是把上面的数拆成"环境 + 弹射"两笔。
    let w_base = lum_mask(&c_zero, &wall, n_wall);
    let w_pt4 = lum_mask(&pt4, &wall, n_wall);
    let w_true = lum_mask(&c_fine, &wall, n_wall) - w_base;
    let w_bounce = (w_pt4 - w_base) - w_true;
    let w_ec = lum_mask(&c_const, &wall, n_wall) - w_base;
    println!(
        "  投影（算术）：2 阶以上弹射 = {:.4}；补上后 常量 → {:.4}（{:+.0}% vs PT4）、探针 → {:.4}（{:+.0}%）",
        w_bounce,
        w_base + w_ec + w_bounce,
        (w_base + w_ec + w_bounce) / w_pt4 * 100.0 - 100.0,
        w_base + w_true + w_bounce,
        (w_base + w_true + w_bounce) / w_pt4 * 100.0 - 100.0
    );
    lines.push(format!(
        "project,wall,{:.5},{:.5},{:.5},{:.5}",
        w_bounce,
        w_base + w_ec + w_bounce,
        w_base + w_true + w_bounce,
        w_pt4
    ));

    // 出图：五联 + 差值
    let mut panels: Vec<Vec<u8>> = Vec::new();
    for img in [&c_zero, &c_const, &c_single, &c_coarse, &c_fine, &pt4] {
        let mut rgb = vec![0u8; CW * CH * 3];
        for i in 0..CW * CH {
            depth_contract::gi::tonemap(img.rgb[i], EXPOSURE, &mut rgb, i);
        }
        panels.push(rgb);
    }
    let refs: Vec<&[u8]> = panels.iter().map(|p| p.as_slice()).collect();
    let (_sw, _sh, strip) = depth_contract::png::hstack(CW, CH, &refs, 3, [18, 18, 18]);
    write_rgb(&out_dir.join("consume_strip.png"), _sw, _sh, &strip)?;

    let mut diff = vec![0u8; CW * CH * 3];
    for i in 0..CW * CH {
        let d = luma(c_const.rgb[i]) - luma(c_fine.rgb[i]);
        let g = ((d * 14.0).clamp(0.0, 1.0) * 255.0) as u8;
        diff[i * 3] = g;
        diff[i * 3 + 1] = g;
        diff[i * 3 + 2] = g;
    }
    let (zw, zh, zimg) = upscale(CW, CH, &diff, 2);
    write_rgb(&out_dir.join("consume_diff.png"), zw, zh, &zimg)?;

    // 环境项**单独**成图：Rad1 是加性的（直射 + 环境 + 弹射），所以
    // (有环境 − 无环境) 就是环境项本身。两张共用同一个色阶，
    // 于是"常量给的是一块均匀的亮毯子、探针给的是一张 AO 图"一眼可见。
    let amb_const: Vec<Vec3> = (0..CW * CH).map(|i| c_const.rgb[i] - c_zero.rgb[i]).collect();
    let amb_probe: Vec<Vec3> = (0..CW * CH).map(|i| c_fine.rgb[i] - c_zero.rgb[i]).collect();
    let mut e_max = 0.0f32;
    for i in 0..CW * CH {
        e_max = e_max.max(luma(amb_const[i])).max(luma(amb_probe[i]));
    }
    let scale = 1.0 / e_max.max(1e-6);
    let mut amb_panels: Vec<Vec<u8>> = Vec::new();
    for amb in [&amb_const, &amb_probe] {
        let mut rgb = vec![0u8; CW * CH * 3];
        for i in 0..CW * CH {
            let g = ((luma(amb[i]) * scale).clamp(0.0, 1.0) * 255.0) as u8;
            rgb[i * 3] = g;
            rgb[i * 3 + 1] = g;
            rgb[i * 3 + 2] = g;
        }
        amb_panels.push(rgb);
    }
    amb_panels.push(diff);
    let refs3: Vec<&[u8]> = amb_panels.iter().map(|p| p.as_slice()).collect();
    let (_aw, _ah, astrip) = depth_contract::png::hstack(CW, CH, &refs3, 3, [18, 18, 18]);
    let (azw, azh, azimg) = upscale(_aw, _ah, &astrip, 2);
    write_rgb(&out_dir.join("consume_ambient.png"), azw, azh, &azimg)?;

    std::fs::write(out_dir.join("consume.csv"), lines.join("\n") + "\n")?;
    println!("\n产物：consume_ambient.png / consume_strip.png / consume_diff.png / consume.csv");
    Ok(())
}

fn bounce2_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{env_irradiance, luma, render_gi, render_gi_env, GiMode, GiScene};
    use depth_contract::math::Vec3 as V3;
    use depth_contract::ibl as I;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::scene::Scene;

    const BW: usize = 240;
    const BH: usize = 160;
    const SMP: usize = 16;
    const EXPOSURE: f32 = 2.6;

    println!("\n===== 第九格：二次弹射（把上一格的算术投影变成实测）=====");

    let cam = base_camera(BW, BH);
    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_env = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_env,
        &tris,
        I::v3(-1.2, 0.3, -1.2),
        I::v3(1.2, 1.2, 1.2),
        [5, 3, 4],
        128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env_const = |_p: V3, n: V3| env_irradiance(sky, n);
    let env_probe = |p: V3, n: V3| grid.at(p, n);

    // 六种"光源"配置：三种阶数 × 两种环境。基座是第 5/8 格的"太阳 only"
    let t0 = Instant::now();
    let mut s_sun = GiScene::corner();
    s_sun.build_bounce_radiance(8);
    let mut s_c1 = GiScene::corner();
    s_c1.build_bounce_env(8, 1, &env_const);
    let mut s_c2 = GiScene::corner();
    s_c2.build_bounce_env(8, 2, &env_const);
    let mut s_p1 = GiScene::corner();
    s_p1.build_bounce_env(8, 1, &env_probe);
    let mut s_p2 = GiScene::corner();
    s_p2.build_bounce_env(8, 2, &env_probe);
    let mut s_p3 = GiScene::corner();
    s_p3.build_bounce_env(8, 3, &env_probe);
    // 收敛档：面片辐亮度烘到不动点，接收面仍然只收**一次** gather
    let mut s_c8 = GiScene::corner();
    s_c8.build_bounce_env(8, 8, &env_const);
    let mut s_p8 = GiScene::corner();
    s_p8.build_bounce_env(8, 8, &env_probe);
    // 同一套收敛解，但 gather 的几何剔除关掉：看那 12% 是不是被这句阈值砍掉的
    let mut s_c8x = GiScene::corner();
    s_c8x.gather_cull = 0.0;
    s_c8x.build_bounce_env(8, 8, &env_const);
    let mut s_p8x = GiScene::corner();
    s_p8x.gather_cull = 0.0;
    s_p8x.build_bounce_env(8, 8, &env_probe);
    // 再加面片密度：221 → 884 片。多阶弹射是"面片之间"传输，粒度比一阶更要紧
    let mut s_p8d2 = GiScene::corner_detail(2);
    s_p8d2.gather_cull = 0.0;
    s_p8d2.build_bounce_env(8, 8, &env_probe);
    let bake_ms = t0.elapsed().as_secs_f64() * 1000.0;

    // 面片能量：诺伊曼级数到底收不收敛（比看图更硬）
    let energy = |s: &GiScene| -> f64 {
        let mut e = 0.0f64;
        for p in &s.patches {
            e += luma(p.l) as f64 * p.area as f64;
        }
        e
    };
    println!(
        "\n-- 面片总辐亮度（Σ l·area）：太阳only {:.4} / 常量1 {:.4} / 常量2 {:.4} / 常量8 {:.4} / 探针1 {:.4} / 探针2 {:.4} / 探针3 {:.4} / 探针8 {:.4}（{} 片，全部烘 {:.2} s）",
        energy(&s_sun),
        energy(&s_c1),
        energy(&s_c2),
        energy(&s_c8),
        energy(&s_p1),
        energy(&s_p2),
        energy(&s_p3),
        energy(&s_p8),
        base.patches.len(),
        bake_ms / 1000.0
    );

    let t1 = Instant::now();
    let pt4 = render_gi(&s_sun, &cam, GiMode::Pt(4), 128, 1);
    let pt4_ms = t1.elapsed().as_secs_f64() * 1000.0;
    // 参照自己收不收敛：PT4 只是 4 个顶点，诺伊曼级数每阶还剩 ~0.65，可能不够
    let t1b = Instant::now();
    let pt8 = render_gi(&s_sun, &cam, GiMode::Pt(8), 128, 1);
    let pt8_ms = t1b.elapsed().as_secs_f64() * 1000.0;

    // (名字, 场景, 模式, 环境源)
    let mut rows: Vec<(&str, depth_contract::gi::GiImage)> = Vec::new();
    let t2 = Instant::now();
    rows.push(("常量 太阳only(1)", render_gi(&s_sun, &cam, GiMode::Rad1, SMP, 1)));
    rows.push((
        "常量 1 阶",
        render_gi_env(&s_c1, &cam, GiMode::RadN(1), SMP, 1, &env_const),
    ));
    rows.push((
        "常量 2 阶",
        render_gi_env(&s_c2, &cam, GiMode::RadN(2), SMP, 1, &env_const),
    ));
    rows.push((
        "探针 1 阶",
        render_gi_env(&s_p1, &cam, GiMode::RadN(1), SMP, 1, &env_probe),
    ));
    rows.push((
        "探针 2 阶",
        render_gi_env(&s_p2, &cam, GiMode::RadN(2), SMP, 1, &env_probe),
    ));
    rows.push((
        "探针 3 阶",
        render_gi_env(&s_p3, &cam, GiMode::RadN(3), SMP, 1, &env_probe),
    ));
    rows.push((
        "常量 收敛(8)",
        render_gi_env(&s_c8, &cam, GiMode::RadN(8), SMP, 1, &env_const),
    ));
    rows.push((
        "探针 收敛(8)",
        render_gi_env(&s_p8, &cam, GiMode::RadN(8), SMP, 1, &env_probe),
    ));
    rows.push((
        "常量 收敛 不剔除",
        render_gi_env(&s_c8x, &cam, GiMode::RadN(8), SMP, 1, &env_const),
    ));
    rows.push((
        "探针 收敛 不剔除",
        render_gi_env(&s_p8x, &cam, GiMode::RadN(8), SMP, 1, &env_probe),
    ));
    rows.push((
        "探针 收敛 不剔 d2",
        render_gi_env(&s_p8d2, &cam, GiMode::RadN(8), SMP, 1, &env_probe),
    ));
    let render_ms = t2.elapsed().as_secs_f64() * 1000.0;

    let tp = depth_contract::gi::trace_primary(&base, &cam);
    let wall: Vec<bool> = (0..BW * BH)
        .map(|i| tp.prim[i] == 1 && tp.normal[i].x > 0.9)
        .collect();
    let ring: Vec<bool> = (0..BW * BH)
        .map(|i| tp.prim[i] == 0 && tp.pos[i].x.abs() < 2.6 && tp.pos[i].z.abs() < 2.6)
        .collect();
    let all_t: Vec<bool> = (0..BW * BH).map(|_| true).collect();
    let n_wall = wall.iter().filter(|b| **b).count().max(1);
    let n_ring = ring.iter().filter(|b| **b).count().max(1);
    let mean = |img: &depth_contract::gi::GiImage, mask: &[bool], n: usize| -> f64 {
        let mut a = 0.0f64;
        for i in 0..BW * BH {
            if mask[i] {
                a += luma(img.rgb[i]) as f64;
            }
        }
        a / n as f64
    };
    let mae = |img: &depth_contract::gi::GiImage, mask: &[bool], n: usize| -> f64 {
        let mut a = 0.0f64;
        for i in 0..BW * BH {
            if mask[i] {
                a += (luma(img.rgb[i]) as f64 - luma(pt4.rgb[i]) as f64).abs();
            }
        }
        a / n as f64
    };
    let w_pt4 = mean(&pt4, &wall, n_wall);
    let r_pt4 = mean(&pt4, &ring, n_ring);

    println!(
        "\n-- 上屏（{BW}×{BH}，{SMP} 采样；PT4 {:.1} s 参照；六张共 {:.1} s）",
        pt4_ms / 1000.0,
        render_ms / 1000.0
    );
    println!(
        "{:<16} {:>9} {:>8} {:>9} {:>8} {:>9} {:>9} {:>9}",
        "配置", "背光面", "%PT4", "地面环", "%PT4", "MAEvsPT4", "背光面MAE", "地面环MAE"
    );
    let mut lines: Vec<String> = Vec::new();
    for (name, img) in &rows {
        let wl = mean(img, &wall, n_wall);
        let rl = mean(img, &ring, n_ring);
        println!(
            "{:<16} {:>9.4} {:>7.1}% {:>9.4} {:>7.1}% {:>9.4} {:>9.4} {:>9.4}",
            name,
            wl,
            wl / w_pt4 * 100.0,
            rl,
            rl / r_pt4 * 100.0,
            mae(img, &all_t, BW * BH),
            mae(img, &wall, n_wall),
            mae(img, &ring, n_ring)
        );
        lines.push(format!(
            "row,{},{:.5},{:.4},{:.5},{:.4},{:.5},{:.5},{:.5}",
            name,
            wl,
            wl / w_pt4 * 100.0,
            rl,
            rl / r_pt4 * 100.0,
            mae(img, &all_t, BW * BH),
            mae(img, &wall, n_wall),
            mae(img, &ring, n_ring)
        ));
    }
    println!(
        "{:<16} {:>9.4} {:>7.1}% {:>9.4} {:>7.1}%",
        "PT4 参照",
        w_pt4,
        100.0,
        r_pt4,
        100.0
    );
    let w8 = mean(&pt8, &wall, n_wall);
    let r8 = mean(&pt8, &ring, n_ring);
    println!(
        "{:<16} {:>9.4} {:>7.1}% {:>9.4} {:>7.1}%   （PT8 用时 {:.1} s；背光面 {:.1} vs PT4）",
        "PT8 参照",
        w8,
        w8 / w_pt4 * 100.0,
        r8,
        r8 / r_pt4 * 100.0,
        pt8_ms / 1000.0,
        (w8 / w_pt4 - 1.0) * 100.0
    );
    lines.push(format!("ref,pt8,{:.5},{:.5}", w8, r8));
    lines.push(format!("ref,pt4,{:.5},{:.5}", w_pt4, r_pt4));

    // 出图：六联 + 只画二次弹射新增的那部分（探针2阶 − 探针1阶）
    let mut panels: Vec<Vec<u8>> = Vec::new();
    for (_n, img) in &rows {
        let mut rgb = vec![0u8; BW * BH * 3];
        for i in 0..BW * BH {
            depth_contract::gi::tonemap(img.rgb[i], EXPOSURE, &mut rgb, i);
        }
        panels.push(rgb);
    }
    let mut p4 = vec![0u8; BW * BH * 3];
    for i in 0..BW * BH {
        depth_contract::gi::tonemap(pt4.rgb[i], EXPOSURE, &mut p4, i);
    }
    panels.push(p4);
    let refs: Vec<&[u8]> = panels.iter().map(|p| p.as_slice()).collect();
    let (sw, sh, strip) = depth_contract::png::hstack(BW, BH, &refs, 3, [18, 18, 18]);
    write_rgb(&out_dir.join("bounce2_strip.png"), sw, sh, &strip)?;

    // 二阶增益：必须在**线性域**算。上一版拿两张 tonemap 后的 8bit 图相减，
    // 增量只有 2–4 个灰阶，×10 之后还是一张黑纸。
    let mut inc = vec![0.0f32; BW * BH];
    let mut mx = 1e-6f32;
    for i in 0..BW * BH {
        let v = (luma(rows[4].1.rgb[i]) - luma(rows[3].1.rgb[i]).max(0.0)).max(0.0);
        inc[i] = v;
        if v > mx {
            mx = v;
        }
    }
    let mut d = vec![0u8; BW * BH * 3];
    for i in 0..BW * BH {
        let g = ((inc[i] / mx).powf(0.6) * 255.0).clamp(0.0, 255.0) as u8;
        d[i * 3] = g;
        d[i * 3 + 1] = g;
        d[i * 3 + 2] = g;
    }
    let (dw, dh, dimg) = upscale(BW, BH, &d, 2);
    write_rgb(&out_dir.join("bounce2_delta.png"), dw, dh, &dimg)?;

    // 残差：常量 1 阶 vs PT4、探针 884 片 vs PT4，**共用色阶**（同一个归一化分母）。
    // 左格该是"一整片"，右格该是"一条边"——这就是两种错的形状差别。
    let mut ra = vec![0.0f32; BW * BH];
    let mut rb = vec![0.0f32; BW * BH];
    let mut amx = 1e-6f32;
    let mut bmx = 1e-6f32;
    for i in 0..BW * BH {
        ra[i] = (luma(rows[1].1.rgb[i]) - luma(pt4.rgb[i])).abs();
        rb[i] = (luma(rows[10].1.rgb[i]) - luma(pt4.rgb[i])).abs();
        if ra[i] > amx {
            amx = ra[i];
        }
        if rb[i] > bmx {
            bmx = rb[i];
        }
    }
    let rmx = amx.max(bmx);
    let mut panels_r: Vec<Vec<u8>> = Vec::new();
    for src in [&ra, &rb] {
        let mut p = vec![0u8; BW * BH * 3];
        for i in 0..BW * BH {
            let g = ((src[i] / rmx).powf(0.6) * 255.0).clamp(0.0, 255.0) as u8;
            p[i * 3] = g;
            p[i * 3 + 1] = g;
            p[i * 3 + 2] = g;
        }
        panels_r.push(p);
    }
    let refs_r: Vec<&[u8]> = panels_r.iter().map(|p| p.as_slice()).collect();
    let (rw, rh, rimg) = depth_contract::png::hstack(BW, BH, &refs_r, 3, [18, 18, 18]);
    write_rgb(&out_dir.join("bounce2_resid.png"), rw, rh, &rimg)?;
    println!(
        "  二阶增益峰值 {:.4}（按峰值归一化）；残差峰值 常量 {:.4} / 探针884 {:.4}（共用色阶）",
        mx, amx, bmx
    );

    std::fs::write(out_dir.join("bounce2.csv"), lines.join("\n") + "\n")?;
    println!("\n产物：bounce2_strip.png / bounce2_delta.png / bounce2.csv");
    Ok(())
}

/// 第十格：栅格不是"越密越好"，它有两条硬前提。
///
/// ① **节点层必须落在接收面所在的平面上**。三线性插值在网格边界处是 clamp：
///    最底层在 y=0.3 m，地面 y=0.01 m 的查询就永远只采到 0.3 m 那一层，
///    接地暗带再怎么加 cell 也补不回来。
/// ② **落在实体内部的节点必须投影到最近表面重烘**。邻域均值只保证"不是黑"，
///    它给的是四周的平均天空；表面朝哪、开多少度天，只有投影知道。
///
/// 这一格扫 cell / 底层高度 / 三种体内节点修法，最后给一条选网格的规则。
fn grid_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, tonemap, GiMode, GiScene};
    use depth_contract::ibl as I;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::scene::{Rng, Scene};

    const GW: usize = 240;
    const GH: usize = 160;
    const SMP: usize = 16;
    const EXPOSURE: f32 = 2.6;
    const GRES: usize = 64;
    const TRUTH_SMP: usize = 4096;
    const SEED: u64 = 0xA5A5;

    println!("\n===== 第十格：栅格间距、层位与体内节点 =====");

    let mut scene = GiScene::corner();
    let cam = base_camera(GW, GH);
    let sky = scene.sky;
    let boxes: Vec<Aabb> = scene
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    // 均匀天空 + 黑遮挡：这一格只量"栅格能不能表示几何可见性"，
    // 不掺高斯壳、不掺太阳。
    let probe_env = Scene { tris: vec![], splats: vec![], bg: sky };

    // 八个固定接收点。前五个是"离方块多远"的剖面 —— 栅格能不能分辨
    // 0.05 m 的接地暗带，全看这一列。
    let pts: [(&str, [f32; 3], [f32; 3]); 8] = [
        ("地面 d=0.05", [1.05, 0.01, 0.0], [0.0, 1.0, 0.0]),
        ("地面 d=0.20", [1.20, 0.01, 0.0], [0.0, 1.0, 0.0]),
        ("地面 d=0.50", [1.50, 0.01, 0.0], [0.0, 1.0, 0.0]),
        ("地面 d=1.00", [2.00, 0.01, 0.0], [0.0, 1.0, 0.0]),
        ("地面 d=2.00", [3.00, 0.01, 0.0], [0.0, 1.0, 0.0]),
        ("方块顶面", [0.0, 2.01, 0.0], [0.0, 1.0, 0.0]),
        ("方块背光面", [1.01, 1.00, 0.0], [1.0, 0.0, 0.0]),
        ("墙根 0.3 m", [4.39, 0.30, 0.0], [-1.0, 0.0, 0.0]),
    ];
    let truth: Vec<Vec3> = pts
        .iter()
        .map(|(_, p, n)| {
            P::irradiance_occl_fn(
                I::v3(p[0], p[1], p[2]),
                I::v3(n[0], n[1], n[2]),
                &boxes,
                TRUTH_SMP,
                SEED,
                |_| sky,
            )
        })
        .collect();

    // 接触带不是"一个点"，是一条剖面 × 一条边。单点会被"恰好落在哪两颗节点之间"
    // 支配（第一版 0.6 比 0.3 还差就是这种运气）；取 35 个点的均值/p95 才稳。
    let mut band: Vec<(Vec3, Vec3, Vec3)> = Vec::new();
    for dx in [0.05f32, 0.10, 0.20, 0.35, 0.50, 0.75, 1.00] {
        for z in [-0.8f32, -0.4, 0.0, 0.4, 0.8] {
            let p = I::v3(1.0 + dx, 0.01, z);
            let n = I::v3(0.0, 1.0, 0.0);
            let gt = P::irradiance_occl_fn(p, n, &boxes, 1024, SEED, |_| sky);
            band.push((p, n, gt));
        }
    }

    // 表面带：方块顶面 + 背光面各 25 点。体内节点修没修对，看这一组，
    // 不能只看"顶面中心"那一个点。
    let mut surf: Vec<(Vec3, Vec3, Vec3)> = Vec::new();
    for x in [-0.8f32, -0.4, 0.0, 0.4, 0.8] {
        for z in [-0.8f32, -0.4, 0.0, 0.4, 0.8] {
            let p = I::v3(x, 2.01, z);
            let n = I::v3(0.0, 1.0, 0.0);
            let gt = P::irradiance_occl_fn(p, n, &boxes, 1024, SEED, |_| sky);
            surf.push((p, n, gt));
        }
    }
    for y in [0.1f32, 0.5, 1.0, 1.5, 1.9] {
        for z in [-0.8f32, -0.4, 0.0, 0.4, 0.8] {
            let p = I::v3(1.01, y, z);
            let n = I::v3(1.0, 0.0, 0.0);
            let gt = P::irradiance_occl_fn(p, n, &boxes, 1024, SEED, |_| sky);
            surf.push((p, n, gt));
        }
    }

    // 覆盖同一块区域：x -1.2..4.8（含墙），y base..2.4（含方块顶），z -1.2..2.4
    // 用 ceil 而不是截断：底层 0.3 时 2.1/1.2=1.75，截断会只到 1.5 m，方块顶 2.01 m
    // 就被 clamp 到实体内部 —— 第一版就是这么把"顶面 100%"测出来的。
    let dims_for = |base: f32, cell: f32| -> [usize; 3] {
        [
            ((6.0f32 / cell).ceil() as usize) + 1,
            (((2.4f32 - base) / cell).ceil() as usize) + 1,
            ((3.6f32 / cell).ceil() as usize) + 1,
        ]
    };
    let build = |base: f32, cell: f32| -> P::Grid {
        P::Grid::build(
            &probe_env,
            &tris,
            I::v3(-1.2, base, -1.2),
            I::v3(cell, cell, cell),
            dims_for(base, cell),
            GRES,
            Variant::Black,
        )
    };

    // 随机查询点：落在实体内、或真值 < 0.08 的点比值没意义（第八格同一套过滤）
    let mut rng = Rng(0xBEEF);
    let mut rand_pts: Vec<(Vec3, Vec3, Vec3)> = Vec::new();
    let mut tries = 0usize;
    while rand_pts.len() < 24 && tries < 24 * 40 {
        tries += 1;
        let p = I::v3(
            -1.2 + rng.f() * 6.0,
            0.02 + rng.f() * 2.38,
            -1.2 + rng.f() * 3.6,
        );
        if boxes.iter().any(|b| P::inside(*b, p, 0.05)) {
            continue;
        }
        let n = random_dir(&mut rng);
        let gt = P::irradiance_occl_fn(p, n, &boxes, 1024, 0x9E37, |_| sky);
        if luma(gt) < 0.08 {
            continue;
        }
        rand_pts.push((p, n, gt));
    }
    println!(
        "随机查询点 {} 个（{} 次尝试；落在实体内 / 真值 < 0.08 的丢掉）",
        rand_pts.len(),
        tries
    );

    let err_of = |e: Vec3, gt: Vec3| -> f64 {
        (luma(e) as f64 - luma(gt) as f64).abs() / luma(gt).max(1e-6) as f64
    };

    let mut lines: Vec<String> = Vec::new();
    lines.push(
        "row,base,cell,nodes,fixed,build_ms,band_mean,band_p95,mean,p95,e005,e020,e050,e100,e200,top,back,wall"
            .into(),
    );

    println!(
        "\n-- 层位 × 间距（均匀天空 + 黑遮挡，{}²/节点）",
        GRES
    );
    println!(
        "{:<6} {:>5} {:>5} {:>6} {:>6} {:>4} {:>8} {:>8} {:>8} {:>8} {:>6} {:>7} {:>7}",
        "层位", "y层", "cell", "节点", "烘s", "修", "带mean", "带p95", "面mean", "面p95", "墙根", "全局mean", "全局p95"
    );
    for (base, cell) in [
        (0.30, 1.2),
        (0.30, 0.6),
        (0.30, 0.3),
        (0.00, 1.2),
        (0.00, 0.6),
        (0.00, 0.3),
    ] {
        // 每一档都先修体内节点，否则"节点越多 → 体内节点越多"会把间距的收益吃掉
        let mut g = build(base, cell);
        let fixed = g.fix_entombed_snap(&probe_env, &tris, GRES, Variant::Black);
        let nodes = g.dims[0] * g.dims[1] * g.dims[2];
        let mut named = Vec::new();
        for (k, (_, p, n)) in pts.iter().enumerate() {
            let e = g.at(I::v3(p[0], p[1], p[2]), I::v3(n[0], n[1], n[2]));
            named.push(err_of(e, truth[k]));
        }
        let mut band_errs: Vec<f32> = Vec::new();
        for (p, n, gt) in &band {
            band_errs.push(err_of(g.at(*p, *n), *gt) as f32);
        }
        let (bm, bp95) = mean_p95(&mut band_errs);
        let mut surf_errs: Vec<f32> = Vec::new();
        for (p, n, gt) in &surf {
            surf_errs.push(err_of(g.at(*p, *n), *gt) as f32);
        }
        let (sm, sp95) = mean_p95(&mut surf_errs);
        let mut rand_errs: Vec<f32> = Vec::new();
        for (p, n, gt) in &rand_pts {
            rand_errs.push(err_of(g.at(*p, *n), *gt) as f32);
        }
        let (m, p95) = mean_p95(&mut rand_errs);
        println!(
            "{:<6} {:>5.2} {:>5.2} {:>6} {:>6.1} {:>4} {:>7.1}% {:>7.1}% {:>5.0}% {:>5.0}% {:>5.0}% {:>6.1}% {:>6.1}%",
            if base > 0.1 { "旧层" } else { "贴面" },
            base,
            cell,
            nodes,
            g.build_ms / 1000.0,
            fixed,
            bm * 100.0,
            bp95 * 100.0,
            sm * 100.0,
            sp95 * 100.0,
            named[7] * 100.0,
            m * 100.0,
            p95 * 100.0,
        );
        lines.push(format!(
            "sweep,{:.2},{:.2},{},{},{:.1},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4}",
            base, cell, nodes, fixed, g.build_ms, bm, bp95, sm, sp95, m, p95,
            named[0], named[1], named[2], named[3], named[4], named[5], named[6], named[7]
        ));
    }

    // ---- 体内节点：三种修法
    println!("\n-- 体内节点（贴面层 cell 0.6 m）：三种修法");
    let base_grid = build(0.0, 0.6);
    let mut inside = 0usize;
    for k in 0..base_grid.dims[2] {
        for j in 0..base_grid.dims[1] {
            for i in 0..base_grid.dims[0] {
                if P::entombed(&tris, base_grid.node_pos(i, j, k)) {
                    inside += 1;
                }
            }
        }
    }
    let mut nb = base_grid.clone();
    let t0 = Instant::now();
    let nb_fixed = nb.fix_entombed(&tris);
    let nb_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let mut sn = base_grid.clone();
    let t1 = Instant::now();
    let sn_fixed = sn.fix_entombed_snap(&probe_env, &tris, GRES, Variant::Black);
    let sn_ms = t1.elapsed().as_secs_f64() * 1000.0;
    println!(
        "  节点 {} / 体内 {}；邻域均值修 {}（{:.2} s）；投影到最近表面修 {}（{:.2} s，含 {} 次捕获）",
        base_grid.dims[0] * base_grid.dims[1] * base_grid.dims[2],
        inside,
        nb_fixed,
        nb_ms / 1000.0,
        sn_fixed,
        sn_ms / 1000.0,
        sn_fixed
    );

    println!(
        "{:<8} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7}",
        "修法", "d0.05", "面mean", "面p95", "带mean", "带p95", "墙根", "mean", "p95"
    );
    lines.push("repair,mode,fixed,ms,band_mean,band_p95,surf_mean,surf_p95,e005,wall,mean,p95".into());
    for (mode, g) in [
        ("不修", &base_grid),
        ("邻域均值", &nb),
        ("投影表面", &sn),
    ] {
        let mut named = Vec::new();
        for (k, (_, p, n)) in pts.iter().enumerate() {
            let e = g.at(I::v3(p[0], p[1], p[2]), I::v3(n[0], n[1], n[2]));
            named.push(err_of(e, truth[k]));
        }
        let mut band_errs: Vec<f32> = Vec::new();
        for (p, n, gt) in &band {
            band_errs.push(err_of(g.at(*p, *n), *gt) as f32);
        }
        let (bm, bp95) = mean_p95(&mut band_errs);
        let mut surf_errs: Vec<f32> = Vec::new();
        for (p, n, gt) in &surf {
            surf_errs.push(err_of(g.at(*p, *n), *gt) as f32);
        }
        let (sm, sp95) = mean_p95(&mut surf_errs);
        let mut rand_errs: Vec<f32> = Vec::new();
        for (p, n, gt) in &rand_pts {
            rand_errs.push(err_of(g.at(*p, *n), *gt) as f32);
        }
        let (m, p95) = mean_p95(&mut rand_errs);
        let fixed = match mode {
            "不修" => 0,
            "邻域均值" => nb_fixed,
            _ => sn_fixed,
        };
        let ms = match mode {
            "不修" => 0.0,
            "邻域均值" => nb_ms,
            _ => sn_ms,
        };
        println!(
            "{:<8} {:>6.0}% {:>6.1}% {:>6.1}% {:>6.1}% {:>6.1}% {:>6.0}% {:>6.1}% {:>6.1}%",
            mode,
            named[0] * 100.0,
            sm * 100.0,
            sp95 * 100.0,
            bm * 100.0,
            bp95 * 100.0,
            named[7] * 100.0,
            m * 100.0,
            p95 * 100.0
        );
        lines.push(format!(
            "repair,{},{},{:.1},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4}",
            mode, fixed, ms, bm, bp95, sm, sp95,
            named[0], named[7], m, p95
        ));
    }

    // ---- 出图：三种修法上屏（Rad1 + 同一张天空环境）
    scene.build_bounce_radiance(8);
    let mut panels: Vec<Vec<u8>> = Vec::new();
    for g in [&base_grid, &nb, &sn] {
        let img = render_gi_env(&scene, &cam, GiMode::Rad1, SMP, 1, &|p, n| g.at(p, n));
        let mut rgb = vec![0u8; GW * GH * 3];
        for i in 0..GW * GH {
            tonemap(img.rgb[i], EXPOSURE, &mut rgb, i);
        }
        panels.push(rgb);
    }
    let refs: Vec<&[u8]> = panels.iter().map(|p| p.as_slice()).collect();
    let (sw, sh, strip) = depth_contract::png::hstack(GW, GH, &refs, 3, [18, 18, 18]);
    write_rgb(&out_dir.join("grid_repair_strip.png"), sw, sh, &strip)?;

    // 投影相对邻域的增量（线性域，按峰值归一化）：修的就是"方块根部那一圈"
    let a = render_gi_env(&scene, &cam, GiMode::Rad1, SMP, 1, &|p, n| nb.at(p, n));
    let b = render_gi_env(&scene, &cam, GiMode::Rad1, SMP, 1, &|p, n| sn.at(p, n));
    let mut inc = vec![0.0f32; GW * GH];
    let mut mx = 1e-6f32;
    for i in 0..GW * GH {
        let v = (luma(b.rgb[i]) - luma(a.rgb[i])).abs();
        inc[i] = v;
        if v > mx {
            mx = v;
        }
    }
    let mut d = vec![0u8; GW * GH * 3];
    for i in 0..GW * GH {
        let g = ((inc[i] / mx).powf(0.6) * 255.0).clamp(0.0, 255.0) as u8;
        d[i * 3] = g;
        d[i * 3 + 1] = g;
        d[i * 3 + 2] = g;
    }
    let (dw, dh, dimg) = upscale(GW, GH, &d, 2);
    write_rgb(&out_dir.join("grid_repair_delta.png"), dw, dh, &dimg)?;

    std::fs::write(out_dir.join("grid_cell.csv"), lines.join("\n") + "\n")?;
    println!("  投影 vs 邻域的增量峰值 {:.4}（线性辐亮度）", mx);
    println!("\n产物：grid_repair_strip.png / grid_repair_delta.png / grid_cell.csv");
    Ok(())
}

/// 第十格：面片怎么划分。
///
/// 上一格把 99.2% 换来了"884 片均匀格"，代价是 16 倍烘焙时间。这一格问：
/// **这些片该铺在哪？** 判据只有一条 —— 一片自己的辐照度不匀，才值得切。
///
/// 顺带修掉一个从第 5 格就存在的 fixture 缺陷：方块的 5 个面片用的是对角线当边，
/// 45 片全塌在底边、法线还是 +y。修完片数不变（221/884），但几何全变，所以上一格重跑。
fn adapt_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi, render_gi_env, GiImage, GiMode, GiScene, SplitCrit};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::scene::Scene;

    const BW: usize = 240;
    const BH: usize = 160;
    const SMP: usize = 16;
    const ORD: usize = 8;

    println!("\n===== 第十一格：面片怎么划分（自适应细分）=====");

    let cam = base_camera(BW, BH);
    let base = GiScene::corner();
    let sky = base.sky;

    // 先说修掉的 bug：表驱动之后面积是可算的
    let faces = GiScene::corner_faces(&base.prims);
    let mut fa = [0.0f32; 3];
    for f in &faces {
        fa[f.kind] += f.len_u * f.len_v;
    }
    println!(
        "-- 面（表驱动）：地面 {:.1} / 方块 {:.1} / 墙 {:.1} m²；基准格 {} 片 → detail1 {} 片",
        fa[0],
        fa[1],
        fa[2],
        faces.len(),
        base.patches.len()
    );
    println!(
        "   旧写法（第 5–9 格）：方块 u/v 取的是对角线，45 片全塌在底边（c.y 恒 0），面积只记 {:.1} m²、法线全 +y",
        (2.0f32 / 9.0) * 45.0
    );

    // 探针栅格（和第九格同一份）
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene,
        &tris,
        I::v3(-1.2, 0.3, -1.2),
        I::v3(1.2, 1.2, 1.2),
        [5, 3, 4],
        128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);

    let pt4 = render_gi(&base, &cam, GiMode::Pt(4), 128, 1);
    let tp = depth_contract::gi::trace_primary(&base, &cam);
    let wall: Vec<bool> = (0..BW * BH)
        .map(|i| tp.prim[i] == 1 && tp.normal[i].x > 0.9)
        .collect();
    let n_wall = wall.iter().filter(|b| **b).count().max(1);
    let mean = |img: &GiImage, mask: &[bool], n: usize| -> f64 {
        let mut a = 0.0f64;
        for i in 0..BW * BH {
            if mask[i] {
                a += luma(img.rgb[i]) as f64;
            }
        }
        a / n as f64
    };
    let mae_all = |a: &GiImage, b: &GiImage| -> f64 {
        let mut s = 0.0f64;
        for i in 0..BW * BH {
            s += (luma(a.rgb[i]) - luma(b.rgb[i])).abs() as f64;
        }
        s / (BW * BH) as f64
    };
    let mae_mask = |a: &GiImage, b: &GiImage, mask: &[bool], n: usize| -> f64 {
        let mut s = 0.0f64;
        for i in 0..BW * BH {
            if mask[i] {
                s += (luma(a.rgb[i]) - luma(b.rgb[i])).abs() as f64;
            }
        }
        s / n as f64
    };

    // (名字, 片数, 烘焙 ms, 贴方块 1.2 m 内的地面片占比, 图)
    let mut rows: Vec<(String, usize, f64, f64, GiImage)> = Vec::new();
    let near_frac = |s: &GiScene| -> f64 {
        let mut n = 0usize;
        let mut k = 0usize;
        for p in &s.patches {
            if p.n.y > 0.9 {
                n += 1;
                if p.c.x.abs() < 2.2 && p.c.z.abs() < 2.2 {
                    k += 1;
                }
            }
        }
        k as f64 / n.max(1) as f64
    };

    for (tag, detail) in [("uniform 221", 1usize), ("uniform 884", 2usize)] {
        let t0 = Instant::now();
        let mut s = GiScene::corner_detail(detail);
        s.gather_cull = 0.0;
        s.build_bounce_env(8, ORD, &env);
        let bake = t0.elapsed().as_secs_f64() * 1000.0;
        let img = render_gi_env(&s, &cam, GiMode::RadN(ORD), SMP, 1, &env);
        let nf = near_frac(&s);
        rows.push((tag.to_string(), s.patches.len(), bake, nf, img));
    }

    for (tag, crit) in [
        ("adapt src .50", SplitCrit::Source(0.50)),
        ("adapt src .25", SplitCrit::Source(0.25)),
        ("adapt src .12", SplitCrit::Source(0.12)),
        ("adapt src .06", SplitCrit::Source(0.06)),
        ("adapt near 2", SplitCrit::Near(2.0)),
        ("adapt near 3", SplitCrit::Near(3.0)),
        ("adapt near 5", SplitCrit::Near(5.0)),
        ("adapt both .12/3", SplitCrit::Both(0.12, 3.0)),
    ] {
        let (mut s, st) = GiScene::corner_adaptive(&env, crit, 3, 0.10);
        s.gather_cull = 0.0;
        let t0 = Instant::now();
        s.build_bounce_env(8, ORD, &env);
        let bake = t0.elapsed().as_secs_f64() * 1000.0;
        let img = render_gi_env(&s, &cam, GiMode::RadN(ORD), SMP, 1, &env);
        let nf = near_frac(&s);
        println!(
            "   {:<15} 片数 {:>4}  地面/方块/墙 {:?}  深度 {:?}  评估 {:.1} ms  烘焙 {:.0} ms",
            tag, st.patches, st.by_kind, st.depth_hist, st.eval_ms, bake
        );
        rows.push((tag.to_string(), st.patches, bake, nf, img));
    }

    let pw = mean(&pt4, &wall, n_wall);
    println!(
        "\n-- 上屏（{}×{}，{} 采样；PT4 128spp 参照，背光面 {:.4}）",
        BW, BH, SMP, pw
    );
    println!(
        "{:<16} {:>6} {:>8} {:>7} {:>9} {:>9} {:>7}",
        "配置", "片数", "烘焙ms", "背光面", "%PT4", "全图MAE", "背光MAE"
    );
    let mut lines = vec![String::from("name,patches,bake_ms,wall_pct,mae_all,mae_wall,near_frac")];
    for (name, n, bake, nf, img) in &rows {
        let wm = mean(img, &wall, n_wall);
        let pct = wm / pw * 100.0;
        let ma = mae_all(img, &pt4);
        let mw = mae_mask(img, &pt4, &wall, n_wall);
        println!(
            "{:<16} {:>6} {:>8.0} {:>8.4} {:>6.1}% {:>9.4} {:>9.4}",
            name, n, bake, wm, pct, ma, mw
        );
        lines.push(format!(
            "{},{},{:.1},{:.2},{:.5},{:.5},{:.3}",
            name, n, bake, pct, ma, mw, nf
        ));
    }

    // 布局图：三格同一坐标范围（顶视，地面面片按格宽着色：越细越亮）
    let mut maps: Vec<Vec<u8>> = Vec::new();
    let mut map_names: Vec<String> = Vec::new();
    for (tag, scene) in [
        ("uniform 884", GiScene::corner_detail(2)),
        ("adapt src .06", GiScene::corner_adaptive(&env, SplitCrit::Source(0.06), 3, 0.10).0),
        ("adapt near 3", GiScene::corner_adaptive(&env, SplitCrit::Near(3.0), 3, 0.10).0),
    ] {
        maps.push(patch_map(&scene, 300, 7.0));
        map_names.push(tag.to_string());
    }
    let refs: Vec<&[u8]> = maps.iter().map(|p| p.as_slice()).collect();
    let (mw2, mh2, mimg) = depth_contract::png::hstack(300, 300, &refs, 4, [14, 14, 16]);
    write_rgb(&out_dir.join("adapt_map.png"), mw2, mh2, &mimg)?;

    // 上屏联图：均匀两档 + 两档自适应 + PT4
    let want = ["uniform 221", "uniform 884", "adapt src .06", "adapt near 3", "adapt both .12/3"];
    let mut panels: Vec<Vec<u8>> = Vec::new();
    for name in want {
        if let Some(r) = rows.iter().find(|r| r.0 == name) {
            let mut p = vec![0u8; BW * BH * 3];
            for i in 0..BW * BH {
                depth_contract::gi::tonemap(r.4.rgb[i], 2.6, &mut p, i);
            }
            panels.push(p);
        }
    }
    let mut p4 = vec![0u8; BW * BH * 3];
    for i in 0..BW * BH {
        depth_contract::gi::tonemap(pt4.rgb[i], 2.6, &mut p4, i);
    }
    panels.push(p4);
    let refs2: Vec<&[u8]> = panels.iter().map(|p| p.as_slice()).collect();
    let (sw, sh, strip) = depth_contract::png::hstack(BW, BH, &refs2, 3, [18, 18, 18]);
    write_rgb(&out_dir.join("adapt_strip.png"), sw, sh, &strip)?;

    std::fs::write(out_dir.join("adapt.csv"), lines.join("\n") + "\n")?;
    println!("\n产物：adapt_map.png / adapt_strip.png / adapt.csv（布局图三格：{}）", map_names.join(" | "));
    Ok(())
}

/// 第十二格：面片法的误差模型 —— 点采样为什么**一定**偏暗，以及怎么不花射线把它补回来。
///
/// 第 11 格的负结果把结论推到了这一步：均匀细分是"点 + 面积"这个模型的最优划分，
/// 想省只能换模型。这一格换掉模型，并且证明换法不止一种、其中一种几乎免费。
///
/// 三条尺子（同一场景、同一烘焙环境，只换"这一片对 q 贡献多少"）：
///   `点`     —— 现在的做法：用片的中心代表整片（ns=1, moments=false）
///   `面积`   —— 面积采样：片内 n×n 子点、每点各打一条遮挡射线（ns=4 / 16）
///   `矩`     —— 二阶矩修正：片内 ⟨e⟩=0、⟨eeᵀ⟩=M 展开到二阶，**零额外射线**
fn moment_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{
        luma, render_gi, render_gi_env, tonemap, GiImage, GiMode, GiScene, MOMENT_K_HI, MOMENT_K_LO,
    };
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::scene::Scene;

    const BW: usize = 240;
    const BH: usize = 160;
    const SMP: usize = 8;
    const ORD: usize = 8;
    const EXPOSURE: f32 = 2.6;

    println!("\n===== 第十二格：面片采样的误差模型（点 → 面积采样 → 二阶矩）=====");

    let cam = base_camera(BW, BH);
    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene,
        &tris,
        I::v3(-1.2, 0.3, -1.2),
        I::v3(1.2, 1.2, 1.2),
        [5, 3, 4],
        128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);

    // 十个"同一场景、不同误差模型"。两个自变量必须分清：
    //   **源侧**（片自己的辐亮度怎么来：中心一点 vs 片内平均）—— 决定"阴影线切过一片时它算亮还是暗"
    //   **核侧**（一片对接收点的贡献怎么积：中心一点 vs 片内子采样 / 二阶矩）
    // 单开任何一个都只到 95–96%；剩下那 4–5% 只可能是两者的**相关项**（亮的半边离接收点更近）。
    let variants: [(&str, usize, usize, bool, usize); 10] = [
        ("点 221 片", 1, 1, false, 1),
        ("核面积 4× 221", 1, 4, false, 1),
        ("核面积 16× 221", 1, 16, false, 1),
        ("矩 221 片", 1, 1, true, 1),
        ("源面积 4× 221", 1, 1, false, 4),
        ("源面积 16× 221", 1, 1, false, 16),
        ("源4×+核4× 221", 1, 4, false, 4),
        ("源16×+核16× 221", 1, 16, false, 16),
        ("点 884 片", 2, 1, false, 1),
        ("源面积 4× 884", 2, 1, false, 4),
    ];
    let mut rows: Vec<(String, usize, usize, f64, f64, GiImage)> = Vec::new();
    let mut bake_all = 0.0f64;
    for (name, detail, ns, mom, na) in variants {
        let t0 = Instant::now();
        let mut s = GiScene::corner_detail(detail);
        s.gather_cull = 0.0;
        s.samples_per_patch = ns;
        s.moments = mom;
        s.patch_area_samples = na;
        s.build_bounce_env(8, ORD, &env);
        let bake = t0.elapsed().as_secs_f64() * 1000.0;
        bake_all += bake;
        // 收敛解自己的总能量：如果 221 片这一列系统性偏低，那问题在"固定点少收了能量"，
        // 而不只是画面上某个区域暗。
        let energy: f64 = s.patches.iter().map(|p| (luma(p.l) as f64) * (p.area as f64)).sum();
        let img = render_gi_env(&s, &cam, GiMode::RadN(ORD), SMP, 1, &env);
        rows.push((name.to_string(), s.patches.len(), ns, bake, energy, img));
    }
    println!("   八种模型全部烘完共 {:.0} ms（8 阶收敛、关剔除）", bake_all);
    let e0 = rows[0].4;
    println!(
        "   总能量 Σl·area：{}",
        rows.iter()
            .map(|r| format!("{} {:.3}({:+.1}%)", r.0, r.4, (r.4 / e0 - 1.0) * 100.0))
            .collect::<Vec<_>>()
            .join(" | ")
    );

    let pt4 = render_gi(&base, &cam, GiMode::Pt(4), 128, 1);
    let tp = depth_contract::gi::trace_primary(&base, &cam);
    let wall: Vec<bool> = (0..BW * BH)
        .map(|i| tp.prim[i] == 1 && tp.normal[i].x > 0.9)
        .collect();
    let ring: Vec<bool> = (0..BW * BH)
        .map(|i| tp.prim[i] == 0 && tp.pos[i].x.abs() < 2.6 && tp.pos[i].z.abs() < 2.6)
        .collect();
    let n_wall = wall.iter().filter(|b| **b).count().max(1);
    let n_ring = ring.iter().filter(|b| **b).count().max(1);
    let mean = |img: &GiImage, mask: &[bool], n: usize| -> f64 {
        let mut a = 0.0f64;
        for i in 0..BW * BH {
            if mask[i] {
                a += luma(img.rgb[i]) as f64;
            }
        }
        a / n as f64
    };
    let mae_all = |a: &GiImage, b: &GiImage| -> f64 {
        let mut s = 0.0f64;
        for i in 0..BW * BH {
            s += (luma(a.rgb[i]) - luma(b.rgb[i])).abs() as f64;
        }
        s / (BW * BH) as f64
    };
    let mae_mask = |a: &GiImage, b: &GiImage, mask: &[bool], n: usize| -> f64 {
        let mut s = 0.0f64;
        for i in 0..BW * BH {
            if mask[i] {
                s += (luma(a.rgb[i]) - luma(b.rgb[i])).abs() as f64;
            }
        }
        s / n as f64
    };
    let w_pt4 = mean(&pt4, &wall, n_wall);
    let r_pt4 = mean(&pt4, &ring, n_ring);

    println!(
        "\n-- 上屏（{BW}×{BH}，{SMP} 采样；PT4 128spp 参照，背光面 {:.4} / 地面环 {:.4}）",
        w_pt4, r_pt4
    );
    println!(
        "{:<14} {:>5} {:>7} {:>7} {:>8} {:>9} {:>7} {:>9} {:>7} {:>9} {:>9}",
        "模型", "片数", "射线/点", "烘焙ms", "能量%", "背光面", "%PT4", "地面环", "%PT4", "全图MAE", "背光MAE"
    );
    let mut lines = vec![String::from(
        "name,patches,rays_per_receiver,bake_ms,energy_pct,wall_pct,ring_pct,mae_all,mae_wall",
    )];
    for (name, n, ns, bake, en, img) in &rows {
        let wm = mean(img, &wall, n_wall);
        let rm = mean(img, &ring, n_ring);
        println!(
            "{:<14} {:>5} {:>7} {:>7.0} {:>7.1} {:>9.4} {:>6.1}% {:>9.4} {:>6.1}% {:>9.4} {:>9.4}",
            name,
            n,
            n * ns,
            bake,
            (en / e0 - 1.0) * 100.0,
            wm,
            wm / w_pt4 * 100.0,
            rm,
            rm / r_pt4 * 100.0,
            mae_all(img, &pt4),
            mae_mask(img, &pt4, &wall, n_wall)
        );
        lines.push(format!(
            "{},{},{},{:.1},{:+.1},{:.4},{:.4},{:.5},{:.5}",
            name,
            n,
            n * ns,
            bake,
            (en / e0 - 1.0) * 100.0,
            wm,
            rm,
            mae_all(img, &pt4),
            mae_mask(img, &pt4, &wall, n_wall)
        ));
    }

    // 残差错在**哪里**：按高度分带。如果那 10% 只堆在竖直面最底下一带，
    // 说明它不是"整片都暗"，而是近场（贴地那片面片的 1/d² 在片的边上发散）。
    {
        let bands: [(&str, f32, f32); 4] = [
            ("0.0–0.5", 0.0, 0.5),
            ("0.5–1.0", 0.5, 1.0),
            ("1.0–1.5", 1.0, 1.5),
            ("1.5–2.0", 1.5, 2.0),
        ];
        println!("\n-- 竖直面按高度分带（点 221 片 vs 点 884 片，同一批像素）");
        println!(
            "{:<12} {:>7} {:>10} {:>10} {:>8}",
            "高度带", "像素", "221 片", "884 片", "221/884"
        );
        for (tag, y0, y1) in bands {
            let mut n = 0usize;
            let mut a = 0.0f64;
            let mut b = 0.0f64;
            for i in 0..BW * BH {
                if wall[i] && tp.pos[i].y >= y0 && tp.pos[i].y < y1 {
                    n += 1;
                    a += luma(rows[0].5.rgb[i]) as f64;
                    b += luma(rows[8].5.rgb[i]) as f64;
                }
            }
            if n == 0 {
                continue;
            }
            println!(
                "{:<12} {:>7} {:>10.4} {:>10.4} {:>7.1}%",
                tag,
                n,
                a / n as f64,
                b / n as f64,
                a / b * 100.0
            );
            lines.push(format!(
                "band,{},{},{},{:.4},{:.1}",
                tag,
                n,
                a / n as f64,
                b / n as f64,
                a / b * 100.0
            ));
        }
    }

    // 矩修正的适用性：K 的分布必须记账。近场（片宽 ~ 距离）时二阶展开会外推，
    // 夹取比例就是"这个模型在多大面积上其实是在猜"。
    let mut sm = GiScene::corner();
    sm.gather_cull = 0.0;
    sm.moments = true;
    sm.build_bounce_env(8, ORD, &env);
    let mut kv: Vec<f32> = Vec::new();
    let mut nclamp = 0usize;
    for i in (0..BW * BH).step_by(4) {
        if !(wall[i] || ring[i]) {
            continue;
        }
        for k in 0..sm.patches.len() {
            let kk = sm.moment_k_at(tp.pos[i], tp.normal[i], k);
            // 只统计真正会进账的那些片（掠射、背面本来就不贡献）
            let v = sm.patches[k].c - tp.pos[i];
            let d2 = v.dot(v);
            if d2 < 1e-6 {
                continue;
            }
            let dir = v * (1.0 / d2.sqrt());
            let cq = tp.normal[i].dot(dir);
            let cp = -(sm.patches[k].n.dot(dir));
            if cq <= 0.0 || cp <= 0.0 || cp * cq / d2 < 1e-9 {
                continue;
            }
            if kk <= MOMENT_K_LO + 1e-6 || kk >= MOMENT_K_HI - 1e-6 {
                nclamp += 1;
            }
            kv.push(kk);
        }
    }
    kv.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let nk = kv.len().max(1);
    let q = |f: f64| -> f32 { kv[((nk as f64 * f) as usize).min(nk - 1)] };
    println!(
        "   K 分布（{} 对接收点×面片，含 {:.2}% 触到夹取边界）：p05 {:.3} / p50 {:.3} / p95 {:.3} / 最大 {:.3}",
        nk,
        nclamp as f64 / nk as f64 * 100.0,
        q(0.05),
        q(0.50),
        q(0.95),
        kv[nk - 1]
    );

    // 上屏联图：点 / 面积 4× / 面积 16× / 矩 / 点 884 / 矩 884 / PT4
    let mut panels: Vec<Vec<u8>> = Vec::new();
    for (_n, _p, _ns, _b, _en, img) in &rows {
        let mut p = vec![0u8; BW * BH * 3];
        for i in 0..BW * BH {
            tonemap(img.rgb[i], EXPOSURE, &mut p, i);
        }
        panels.push(p);
    }
    let mut p4 = vec![0u8; BW * BH * 3];
    for i in 0..BW * BH {
        tonemap(pt4.rgb[i], EXPOSURE, &mut p4, i);
    }
    panels.push(p4);
    let refs: Vec<&[u8]> = panels.iter().map(|p| p.as_slice()).collect();
    let (sw, sh, strip) = hstack(BW, BH, &refs, 3, [18, 18, 18]);
    write_rgb(&out_dir.join("moment_strip.png"), sw, sh, &strip)?;

    // 残差：点 221 vs PT4、矩 221 vs PT4，**共用色阶**。左边该是"整面偏暗"，
    // 右边该只剩影子线 —— 这一对图就是"模型错了"与"采样不够"的分界。
    let mut ra = vec![0.0f32; BW * BH];
    let mut rb = vec![0.0f32; BW * BH];
    let mut amx = 1e-6f32;
    let mut bmx = 1e-6f32;
    for i in 0..BW * BH {
        ra[i] = (luma(rows[0].5.rgb[i]) - luma(pt4.rgb[i])).abs();
        rb[i] = (luma(rows[3].5.rgb[i]) - luma(pt4.rgb[i])).abs();
        amx = amx.max(ra[i]);
        bmx = bmx.max(rb[i]);
    }
    let rmx = amx.max(bmx);
    let mut pr: Vec<Vec<u8>> = Vec::new();
    for src in [&ra, &rb] {
        let mut p = vec![0u8; BW * BH * 3];
        for i in 0..BW * BH {
            let g = ((src[i] / rmx).powf(0.6) * 255.0).clamp(0.0, 255.0) as u8;
            p[i * 3] = g;
            p[i * 3 + 1] = g;
            p[i * 3 + 2] = g;
        }
        pr.push(p);
    }
    let refs_r: Vec<&[u8]> = pr.iter().map(|p| p.as_slice()).collect();
    let (rw, rh, rimg) = hstack(BW, BH, &refs_r, 3, [18, 18, 18]);
    write_rgb(&out_dir.join("moment_resid.png"), rw, rh, &rimg)?;
    println!(
        "   残差峰值 点 {:.4} / 矩 {:.4}（共用色阶）；K 夹取 {:.2}%",
        amx,
        bmx,
        nclamp as f64 / nk as f64 * 100.0
    );

    std::fs::write(out_dir.join("moment.csv"), lines.join("\n") + "\n")?;
    println!("\n产物：moment_strip.png / moment_resid.png / moment.csv");
    Ok(())
}

/// 第十三格：**近场解析形状因子**（Lambert 闭式）。
///
/// 第 12 格把"加采样"这条路封死了：不管核侧、源侧还是两侧一起，都撞 97.9% 的天花板，
/// 而均匀 884 片是 101%。残差集中在竖直面贴地那一带（85.6%），形状是近场 ——
/// 1/d⁴ 在片的边上几乎发散，任何固定阶求积都只能从下方逼近（收敛是对数的）。
///
/// 这一格把"片 = 一个点 + 一块面积"里的"面积"真的积出来：
/// `form_factor_exact` 用三项初等原函数（atan）算出 ∫ cos_p·cos_q/|r|² dA，
/// **零额外射线**，只在每条边上多两次 atan。
fn exact_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{
        form_factor_exact, luma, render_gi, render_gi_env, tonemap, GiImage, GiMode, GiScene,
    };
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::scene::Scene;

    const BW: usize = 240;
    const BH: usize = 160;
    const SMP: usize = 6;
    const ORD: usize = 8;
    const EXPOSURE: f32 = 2.6;

    println!("\n===== 第十三格：近场解析形状因子（Lambert 闭式）=====");

    let cam = base_camera(BW, BH);
    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene,
        &tris,
        I::v3(-1.2, 0.3, -1.2),
        I::v3(1.2, 1.2, 1.2),
        [5, 3, 4],
        128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);

    // 先验闭式：抽 6 对"接收点 × 近场片"，拿 64×64 中点求积当参照。
    // 这一步是这一格的地基 —— 常数错 2π 倍会在这里当场露出来。
    println!("\n-- 闭式 vs 64×64 数值积分（近场那几片）");
    {
        let s = GiScene::corner_detail(1);
        let pts: [(V3, V3); 3] = [
            (V3::new(1.01, 0.10, 0.0), V3::new(1.0, 0.0, 0.0)),
            (V3::new(1.01, 1.00, 0.0), V3::new(1.0, 0.0, 0.0)),
            (V3::new(4.39, 0.30, 0.0), V3::new(-1.0, 0.0, 0.0)),
        ];
        let mut worst = 0.0f32;
        for (q, nq) in pts {
            // 该接收点看到的最近 3 片
            let mut cand: Vec<(f32, usize)> = s
                .patches
                .iter()
                .enumerate()
                .map(|(k, p)| (depth_contract::gi::dist_point_patch(q, p), k))
                .collect();
            cand.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            for (dmin, k) in cand.iter().take(3) {
                let p = &s.patches[*k];
                let exact = form_factor_exact(q, nq, p);
                // 中点求积（64×64），每个子点各自判 cos，不加剔除
                let mut num = 0.0f64;
                let n = 64usize;
                for i in 0..n {
                    for j in 0..n {
                        let su = 2.0 * (i as f32 + 0.5) / n as f32 - 1.0;
                        let sv = 2.0 * (j as f32 + 0.5) / n as f32 - 1.0;
                        let pp = p.c + p.eu * su + p.ev * sv;
                        let v = pp - q;
                        let d2 = v.dot(v);
                        if d2 < 1e-8 {
                            continue;
                        }
                        let dir = v * (1.0 / d2.sqrt());
                        let cq = nq.dot(dir);
                        let cp = -(p.n.dot(dir));
                        if cq <= 0.0 || cp <= 0.0 {
                            continue;
                        }
                        num += (cp * cq / d2) as f64;
                    }
                }
                let num = (num * (p.area / (n * n) as f32) as f64) as f32;
                let rel = if num > 1e-9 { (exact / num - 1.0).abs() } else { 0.0 };
                let ff_ok = depth_contract::gi::patch_front_facing(q, nq, p);
                if ff_ok {
                    worst = worst.max(rel);
                }
                if exact <= 1e-6 && num > 1e-6 {
                    // 自检：闭式归零但求积非零 → 把每一项摊开看
                    let hu = p.eu.dot(p.eu).sqrt();
                    let hv = p.ev.dot(p.ev).sqrt();
                    let eu = p.eu * (1.0 / hu);
                    let ev = p.ev * (1.0 / hv);
                    let s = p.n.dot(q - p.c);
                    let uc = (p.c - q).dot(eu);
                    let vc = (p.c - q).dot(ev);
                    let a = nq.dot(eu);
                    let b = nq.dot(ev);
                    let c = -s * nq.dot(p.n);
                    println!(
                        "     [dbg] s={:.4} uc={:.3} vc={:.3} hu={:.3} hv={:.3} a={:+.3} b={:+.3} c={:+.3} n_p=({:.2},{:.2},{:.2}) n_q=({:.2},{:.2},{:.2})",
                        s, uc, vc, hu, hv, a, b, c, p.n.x, p.n.y, p.n.z, nq.x, nq.y, nq.z
                    );
                }
                println!(
                    "   q({:.2},{:.2},{:.2}) 片#{:<4} d_min {:.3} m  {}  闭式 {:.5} / 求积 {:.5}  差 {:+.2}%",
                    q.x, q.y, q.z, k, dmin, if ff_ok { "正侧  " } else { "跨切线" }, exact, num,
                    if num > 1e-9 { (exact / num - 1.0) * 100.0 } else { 0.0 }
                );
            }
        }
        println!("   正侧片最大相对差 {:.2}%（跨切线那几片不能用闭式，见 patch_front_facing）", worst * 100.0);
    }

    let variants: [(&str, usize, bool, f32, bool); 6] = [
        ("点 221 片", 1, false, 0.0, false),
        ("形状因子 221 全", 1, true, 0.0, false),
        ("形状因子 221 正侧", 1, true, 0.0, true),
        ("形状因子 221 正侧+近3×", 1, true, 3.0, true),
        ("点 884 片", 2, false, 0.0, false),
        ("形状因子 884 正侧", 2, true, 0.0, true),
    ];
    let mut rows: Vec<(String, usize, f64, GiImage)> = Vec::new();
    for (name, detail, sf, near, front) in variants {
        let t0 = Instant::now();
        let mut s = GiScene::corner_detail(detail);
        s.gather_cull = 0.0;
        s.shape_factor = sf;
        s.shape_factor_near = near;
        s.shape_front_only = front;
        s.build_bounce_env(8, ORD, &env);
        let bake = t0.elapsed().as_secs_f64() * 1000.0;
        let t1 = Instant::now();
        let img = render_gi_env(&s, &cam, GiMode::RadN(ORD), SMP, 1, &env);
        let ren = t1.elapsed().as_secs_f64() * 1000.0;
        println!(
            "   {:<18} 片数 {:>4}  烘焙 {:>5.0} ms  上屏 {:>6.0} ms",
            name,
            s.patches.len(),
            bake,
            ren
        );
        rows.push((name.to_string(), s.patches.len(), ren, img));
    }
    let pt4 = render_gi(&base, &cam, GiMode::Pt(4), 128, 1);

    let tp = depth_contract::gi::trace_primary(&base, &cam);
    let wall: Vec<bool> = (0..BW * BH)
        .map(|i| tp.prim[i] == 1 && tp.normal[i].x > 0.9)
        .collect();
    let ring: Vec<bool> = (0..BW * BH)
        .map(|i| tp.prim[i] == 0 && tp.pos[i].x.abs() < 2.6 && tp.pos[i].z.abs() < 2.6)
        .collect();
    let n_wall = wall.iter().filter(|b| **b).count().max(1);
    let n_ring = ring.iter().filter(|b| **b).count().max(1);
    let mean = |img: &GiImage, mask: &[bool], n: usize| -> f64 {
        let mut a = 0.0f64;
        for i in 0..BW * BH {
            if mask[i] {
                a += luma(img.rgb[i]) as f64;
            }
        }
        a / n as f64
    };
    let mae_all = |a: &GiImage, b: &GiImage| -> f64 {
        let mut s = 0.0f64;
        for i in 0..BW * BH {
            s += (luma(a.rgb[i]) - luma(b.rgb[i])).abs() as f64;
        }
        s / (BW * BH) as f64
    };
    let w_pt4 = mean(&pt4, &wall, n_wall);
    let r_pt4 = mean(&pt4, &ring, n_ring);

    println!(
        "\n-- 上屏（{BW}×{BH}，{SMP} 采样；PT4 128spp 参照，背光面 {:.4} / 地面环 {:.4}）",
        w_pt4, r_pt4
    );
    println!(
        "{:<18} {:>5} {:>9} {:>7} {:>9} {:>7} {:>9}",
        "模型", "片数", "上屏ms", "背光面", "%PT4", "地面环", "%PT4"
    );
    let mut lines = vec![String::from("name,patches,render_ms,wall_luma,ring_luma,mae_all")];
    for (name, n, ren, img) in &rows {
        let wm = mean(img, &wall, n_wall);
        let rm = mean(img, &ring, n_ring);
        println!(
            "{:<18} {:>5} {:>9.0} {:>9.4} {:>6.1}% {:>9.4} {:>6.1}%",
            name,
            n,
            ren,
            wm,
            wm / w_pt4 * 100.0,
            rm,
            rm / r_pt4 * 100.0
        );
        lines.push(format!(
            "{},{},{:.0},{:.4},{:.4},{:.5}",
            name,
            n,
            ren,
            wm,
            rm,
            mae_all(img, &pt4)
        ));
    }

    // 贴地那一带是关键：第 12 格在这里差 14.4 个点
    {
        let bands: [(&str, f32, f32); 4] = [
            ("0.0–0.5", 0.0, 0.5),
            ("0.5–1.0", 0.5, 1.0),
            ("1.0–1.5", 1.0, 1.5),
            ("1.5–2.0", 1.5, 2.0),
        ];
        println!("\n-- 竖直面按高度分带（%PT4）");
        println!(
            "{:<12} {:>7} {:>12} {:>12} {:>12}",
            "高度带", "像素", "点 221", "形状正侧 221", "点 884"
        );
        for (tag, y0, y1) in bands {
            let mut n = 0usize;
            let (mut t, mut a, mut b, mut c) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
            for i in 0..BW * BH {
                if wall[i] && tp.pos[i].y >= y0 && tp.pos[i].y < y1 {
                    n += 1;
                    t += luma(pt4.rgb[i]) as f64;
                    a += luma(rows[0].3.rgb[i]) as f64;
                    b += luma(rows[2].3.rgb[i]) as f64;
                    c += luma(rows[4].3.rgb[i]) as f64;
                }
            }
            if n == 0 {
                continue;
            }
            println!(
                "{:<12} {:>7} {:>11.1}% {:>11.1}% {:>11.1}%",
                tag,
                n,
                a / t * 100.0,
                b / t * 100.0,
                c / t * 100.0
            );
            lines.push(format!(
                "band,{},{},{:.1},{:.1},{:.1}",
                tag,
                n,
                a / t * 100.0,
                b / t * 100.0,
                c / t * 100.0
            ));
        }
    }

    // 跨切线统计：这一格真正的拦路虎是"近场片跨接收点切平面"，
    // 而直角相交的几何里这几乎是必然（墙脚那圈地面片正好被墙的切平面切开）。
    println!("\n-- 近场片有多少跨切线（d < 3×片宽 的那些）");
    {
        let s = GiScene::corner_detail(1);
        let mut rows_t: Vec<(String, usize, usize)> = Vec::new();
        let wall_pts: [(V3, V3, &str); 4] = [
            (V3::new(4.39, 0.10, 0.0), V3::new(-1.0, 0.0, 0.0), "墙脚 y=0.1"),
            (V3::new(4.39, 0.50, 0.0), V3::new(-1.0, 0.0, 0.0), "墙腰 y=0.5"),
            (V3::new(4.39, 1.50, 0.0), V3::new(-1.0, 0.0, 0.0), "墙上 y=1.5"),
            (V3::new(4.39, 0.10, 3.0), V3::new(-1.0, 0.0, 0.0), "墙脚 远端 z=3"),
        ];
        let box_pts: [(V3, V3, &str); 3] = [
            (V3::new(1.01, 0.10, 0.0), V3::new(1.0, 0.0, 0.0), "方块脚 y=0.1"),
            (V3::new(1.01, 1.00, 0.0), V3::new(1.0, 0.0, 0.0), "方块腰 y=1.0"),
            (V3::new(0.0, 0.10, 1.01), V3::new(0.0, 0.0, 1.0), "方块脚 +z"),
        ];
        for (q, nq, tag) in wall_pts.iter().chain(box_pts.iter()) {
            let mut tot = 0usize;
            let mut strad = 0usize;
            for p in &s.patches {
                let w = p.area.sqrt();
                let d = depth_contract::gi::dist_point_patch(*q, p);
                if d >= 3.0 * w {
                    continue;
                }
                tot += 1;
                if !depth_contract::gi::patch_front_facing(*q, *nq, p) {
                    strad += 1;
                }
            }
            println!(
                "   {:<14} 近场片 {:>3}，跨切线 {:>3}（{:.0}%）",
                tag,
                tot,
                strad,
                strad as f32 / tot.max(1) as f32 * 100.0
            );
            rows_t.push((tag.to_string(), tot, strad));
        }
        let tot: usize = rows_t.iter().map(|r| r.1).sum();
        let strad: usize = rows_t.iter().map(|r| r.2).sum();
        println!(
            "   合计 {}/{} 跨切线（{:.0}%）→ 闭式在这种直角相交几何里几乎永远不能直接用",
            strad,
            tot,
            strad as f32 / tot.max(1) as f32 * 100.0
        );
    }

    // 上屏联图：点 221 / 形状因子 221 / 形状因子近3× / 点 884 / 形状因子 884 / PT4
    let mut panels: Vec<Vec<u8>> = Vec::new();
    for (_n, _p, _r, img) in &rows {
        let mut p = vec![0u8; BW * BH * 3];
        for i in 0..BW * BH {
            tonemap(img.rgb[i], EXPOSURE, &mut p, i);
        }
        panels.push(p);
    }
    let mut p4 = vec![0u8; BW * BH * 3];
    for i in 0..BW * BH {
        tonemap(pt4.rgb[i], EXPOSURE, &mut p4, i);
    }
    panels.push(p4);
    let refs: Vec<&[u8]> = panels.iter().map(|p| p.as_slice()).collect();
    let (sw, sh, strip) = hstack(BW, BH, &refs, 3, [18, 18, 18]);
    write_rgb(&out_dir.join("exact_strip.png"), sw, sh, &strip)?;

    // 残差：点 221 vs 形状因子 221，共用色阶
    let mut ra = vec![0.0f32; BW * BH];
    let mut rb = vec![0.0f32; BW * BH];
    let mut amx = 1e-6f32;
    let mut bmx = 1e-6f32;
    for i in 0..BW * BH {
        ra[i] = (luma(rows[0].3.rgb[i]) - luma(pt4.rgb[i])).abs();
        rb[i] = (luma(rows[1].3.rgb[i]) - luma(pt4.rgb[i])).abs();
        amx = amx.max(ra[i]);
        bmx = bmx.max(rb[i]);
    }
    let rmx = amx.max(bmx);
    let mut pr: Vec<Vec<u8>> = Vec::new();
    for src in [&ra, &rb] {
        let mut p = vec![0u8; BW * BH * 3];
        for i in 0..BW * BH {
            let g = ((src[i] / rmx).powf(0.6) * 255.0).clamp(0.0, 255.0) as u8;
            p[i * 3] = g;
            p[i * 3 + 1] = g;
            p[i * 3 + 2] = g;
        }
        pr.push(p);
    }
    let refs_r: Vec<&[u8]> = pr.iter().map(|p| p.as_slice()).collect();
    let (rw, rh, rimg) = hstack(BW, BH, &refs_r, 3, [18, 18, 18]);
    write_rgb(&out_dir.join("exact_resid.png"), rw, rh, &rimg)?;
    println!("\n   残差峰值 点 {:.4} / 形状因子 {:.4}（共用色阶）", amx, bmx);

    std::fs::write(out_dir.join("exact.csv"), lines.join("\n") + "\n")?;
    println!("\n产物：exact_strip.png / exact_resid.png / exact.csv");
    Ok(())
}

/// 第十四格：**屏幕空间反射（SSR）** —— 金属感的来源，也是伪影的来源。
///
/// 参照是解析的：反射方向用 `GiScene::trace` 求交，打中点上的辐亮度用**同一套**
/// 辐射度模型（太阳 + 探针环境 + 一次弹射）算。所以这一格量的是
/// "屏幕空间 vs 一条真射线"的差，不是 GI 模型准不准。
fn ssr_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, tonemap, GiMode, GiScene};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::scene::Scene;
    use depth_contract::ssr::{fresnel_dielectric, trace_ssr, SsrMiss, SsrParams};

    const BW: usize = 160;
    const BH: usize = 120;
    const EXPOSURE: f32 = 2.6;
    const F0: f32 = 0.04; // 抛光地砖/清漆

    println!("\n===== 第十四格：屏幕空间反射（解析镜面当参照）=====");

    let cam = base_camera(BW, BH);
    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene,
        &tris,
        I::v3(-1.2, 0.3, -1.2),
        I::v3(1.2, 1.2, 1.2),
        [5, 3, 4],
        128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);

    // 一帧"已经渲好的"漫反射图：SSR 就 march 这张。1 spp，硬阴影，全确定。
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &env);

    // 反射面：地面
    let floor_px: Vec<usize> = (0..BW * BH)
        .filter(|i| gi.prim[*i] == 0 && gi.normal[*i].y > 0.9)
        .collect();
    println!(
        "\n-- 场景：corner 221 片 / 地面反射（F0 {:.2}）/ {}×{} / 地面 {} px（{:.0}%）",
        F0,
        BW,
        BH,
        floor_px.len(),
        floor_px.len() as f32 / (BW * BH) as f32 * 100.0
    );

    // 打中点上的辐亮度：和 `render_gi_env` 的 Rad1 分支逐字一致
    let shade = |q: V3, nq: V3, prim: usize, rng: &mut depth_contract::gi::Rng| -> V3 {
        let alb = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            alb.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            alb.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            alb.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };

    let prm = SsrParams::default();
    let mut rng = depth_contract::gi::Rng(7);

    // 真值必须分两类，否则口径会错：真值打到几何（A）、真值就是天空（B）。
    // A 里"走满步数"是失败；B 里"走满步数"恰恰是正确答案（只要 fallback 给天空）。
    let mut a_n = 0usize;
    let mut a_truth = 0.0f64;
    let mut a_hit = 0usize;
    let mut a_off = 0usize;
    let mut a_exh = 0usize;
    let mut a_nofb = 0.0f64;
    let mut a_nofb_err = 0.0f64;
    let mut a_sky = 0.0f64;
    let mut a_sky_err = 0.0f64;
    let mut geo_ok = 0usize;
    let mut geo_bad = 0usize;
    let mut b_n = 0usize;
    let mut b_wrong = 0usize;
    let mut b_truth = 0.0f64;
    let mut b_sky = 0.0f64;
    let mut b_sky_err = 0.0f64;
    // 「错的 fallback」：拿漫反射辐照度当镜面 fallback
    let mut e_sum = 0.0f64;
    let mut e_err = 0.0f64;
    // 先把真值抽出来（每个地面像素一次解析求交 + 一次辐亮度），后面两遍都复用
    struct Fact { i: usize, p: V3, n: V3, v: V3, f: f32, truth: V3, truth_p: Option<V3> }
    let mut facts: Vec<Fact> = Vec::with_capacity(floor_px.len());
    for &i in &floor_px {
        let p = gi.pos[i];
        let n = gi.normal[i];
        let v = (p - cam.eye).normalize();
        let f = fresnel_dielectric(v.dot(n), F0);
        let rr = (v - n * (2.0 * v.dot(n))).normalize();
        let (truth, truth_p) = match s.trace(p + n * 1e-4, rr) {
            Some(h) if h.t < 40.0 => (shade(h.p, h.n, h.prim, &mut rng), Some(h.p)),
            _ => (sky, None),
        };
        let truth_c = V3::new(truth.x * f, truth.y * f, truth.z * f);
        facts.push(Fact { i, p, n, v, f, truth: truth_c, truth_p });
    }

    let mut truth_px = vec![V3::new(0.0, 0.0, 0.0); BW * BH];
    let mut nofb_px = vec![V3::new(0.0, 0.0, 0.0); BW * BH];
    let mut env_px = vec![V3::new(0.0, 0.0, 0.0); BW * BH];

    let t_start = Instant::now();
    for fact in &facts {
        let (i, p, n, v, f) = (fact.i, fact.p, fact.n, fact.v, fact.f);
        let truth_c = fact.truth;
        let truth_p = fact.truth_p;
        // SSR
        let r = trace_ssr(&cam, &gi, p, n, v, &prm);
        let (miss_kind, ssr_c) = match r {
            Ok(h) => {
                (None, V3::new(h.color.x * f, h.color.y * f, h.color.z * f))
            }
            Err(k) => (Some(k), V3::new(0.0, 0.0, 0.0)),
        };
        // 镜面 fallback 必须是**辐亮度**（沿反射方向看到的天空），
        // 不是漫反射辐照度（那是余弦加权后的"总入射能量"）。这一条单独记一个数。
        let sky_c = V3::new(sky.x * f, sky.y * f, sky.z * f);
        let fb_irr = env(p, n);
        let wrong_c = V3::new(fb_irr.x * f, fb_irr.y * f, fb_irr.z * f);
        let skyfb_c = match miss_kind {
            None => ssr_c,
            Some(_) => sky_c,
        };
        e_sum += luma(wrong_c) as f64;
        e_err += (luma(wrong_c) - luma(truth_c)).abs() as f64;

        match truth_p {
            Some(tp) => {
                // A：真值打到几何
                a_n += 1;
                a_truth += luma(truth_c) as f64;
                match miss_kind {
                    None => {
                        a_hit += 1;
                        if let (Ok(h), true) = (r, true) {
                            if (gi.pos[h.idx] - tp).length() <= 0.2 {
                                geo_ok += 1
                            } else {
                                geo_bad += 1
                            }
                        }
                    }
                    Some(SsrMiss::OffScreen) => a_off += 1,
                    Some(SsrMiss::Exhausted) => a_exh += 1,
                }
                a_nofb += luma(ssr_c) as f64;
                a_nofb_err += (luma(ssr_c) - luma(truth_c)).abs() as f64;
                a_sky += luma(skyfb_c) as f64;
                a_sky_err += (luma(skyfb_c) - luma(truth_c)).abs() as f64;
            }
            None => {
                // B：真值就是天空
                b_n += 1;
                b_truth += luma(sky_c) as f64;
                if miss_kind.is_none() {
                    b_wrong += 1; // 本该是天空，却打到了几何 → 错命中
                }
                b_sky += luma(skyfb_c) as f64;
                b_sky_err += (luma(skyfb_c) - luma(truth_c)).abs() as f64;
            }
        }
        truth_px[i] = truth_c;
        nofb_px[i] = ssr_c;
        env_px[i] = skyfb_c;
    }
    let ms = t_start.elapsed().as_secs_f64() * 1000.0;

    let tally = (a_n + b_n) as f64;
    println!(
        "   {} px / {:.0} ms（真值含 221 片 gather，单线程 CPU）",
        a_n + b_n,
        ms
    );
    println!(
        "\n-- 真值分两类：A 打到几何 {} px（{:.1}%）/ B 就是天空 {} px（{:.1}%）",
        a_n,
        a_n as f64 / tally * 100.0,
        b_n,
        b_n as f64 / tally * 100.0
    );
    println!(
        "-- A 类覆盖：命中 {:.1}% / 跑出屏幕 {:.1}% / 走满 {} px（{:.1}%）",
        a_hit as f64 / a_n.max(1) as f64 * 100.0,
        a_off as f64 / a_n.max(1) as f64 * 100.0,
        a_exh,
        a_exh as f64 / a_n.max(1) as f64 * 100.0
    );
    println!(
        "-- A 类几何：打错地方（屏幕 hit 点距真值 hit 点 > 0.2 m）{:.1}%（{} / {}）",
        geo_bad as f64 / (geo_ok + geo_bad).max(1) as f64 * 100.0,
        geo_bad,
        geo_ok + geo_bad
    );
    println!(
        "-- B 类：本该是天空却打到几何 {:.1}%（{} / {}）",
        b_wrong as f64 / b_n.max(1) as f64 * 100.0,
        b_wrong,
        b_n
    );
    println!("\n-- 反射通道（只算 F·L，不含地面自己的漫反射；色阶按真值归一）");
    println!(
        "{:<22} {:>10} {:>9} {:>9}",
        "变体", "均值/真值", "MAE", "相对误差"
    );
    println!("{:<22} {:>10.1}% {:>9.4} {:>8.1}%", "真值", 100.0, 0.0, 0.0);
    let ar = if a_truth > 0.0 { a_truth } else { 1.0 };
    println!(
        "{:<22} {:>10.1}% {:>9.4} {:>8.1}%",
        "A·SSR 无 fallback",
        a_nofb / ar * 100.0,
        a_nofb_err / a_n.max(1) as f64,
        a_nofb_err / ar * 100.0
    );
    println!(
        "{:<22} {:>10.1}% {:>9.4} {:>8.1}%",
        "A·SSR + 天空 fallback",
        a_sky / ar * 100.0,
        a_sky_err / a_n.max(1) as f64,
        a_sky_err / ar * 100.0
    );
    let br = if b_truth > 0.0 { b_truth } else { 1.0 };
    println!(
        "{:<22} {:>10.1}% {:>9.4} {:>8.1}%",
        "B·SSR + 天空 fallback",
        b_sky / br * 100.0,
        b_sky_err / b_n.max(1) as f64,
        b_sky_err / br * 100.0
    );
    println!(
        "{:<22} {:>10.1}% {:>9.4} {:>8.1}%（拿辐照度当镜面就是这块亮）",
        "全域·辐照度 fallback",
        e_sum / (a_truth + b_truth) * 100.0,
        e_err / tally,
        e_err / (a_truth + b_truth) * 100.0
    );

    // 换机位：同样的算法、同样的一帧，只有"反射内容在不在屏幕里"变了。
    // 这一条才是这一格的结论 —— SSR 的误差主要由取景决定，不由积分器决定。
    println!("\n-- 换机位（同算法，只看取景）：贴地掠视，反射内容大半在屏幕外");
    let cam2 = depth_contract::scene::Camera::new(
        V3::new(2.60, 0.12, 3.20),
        V3::new(0.40, 0.30, -2.00),
        60.0,
        0.05,
        200.0,
        BW,
        BH,
    );
    let gi2 = render_gi_env(&s, &cam2, GiMode::RadN(4), 1, 1, &env);
    let st2 = depth_contract::ssr::measure(
        &cam2,
        &s,
        &gi2,
        &mut |q, nq, prim, rng| shade(q, nq, prim, rng),
        sky,
        &prm,
        0,
        V3::new(0.0, 1.0, 0.0),
        F0,
    );
    println!(
        "   地面 {} px；A 打到几何 {} px / B 天空 {} px",
        st2.refl_px, st2.a_n, st2.b_n
    );
    if st2.a_n > 0 {
        println!(
            "   A 类：命中 {:.1}% / 跑出屏幕 {:.1}% / 走满 {:.1}% / 打错 {:.1}%",
            st2.a_hit as f64 / st2.a_n as f64 * 100.0,
            st2.a_off as f64 / st2.a_n as f64 * 100.0,
            st2.a_exh as f64 / st2.a_n as f64 * 100.0,
            st2.a_geo_bad as f64 / st2.a_geo_tot.max(1) as f64 * 100.0
        );
        let ar2 = st2.a_truth_sum.max(1e-9);
        println!(
            "   A 类反射通道：均值 {:.1}% / 相对误差 {:.1}%（机位 1 是 99.5% / 6.9%）",
            st2.a_sum_sky / ar2 * 100.0,
            st2.a_err_sky / ar2 * 100.0
        );
    }
    println!(
        "   B 类：本该是天空却打到几何 {:.1}%（{} / {}）",
        st2.b_wrong as f64 / st2.b_n.max(1) as f64 * 100.0,
        st2.b_wrong,
        st2.b_n
    );

    // 第三种取景：**正对一面竖直镜子**（车门的侧面、正对的墙就是这个几何）。
    // 平面镜的反射线水平分量永远和视线反号 —— 你正对镜子，反射里就是你自己背后，
    // 而那部分几乎全在屏幕外。这才是 SSR 的结构性缺口，也是它在车身上翻车的地方。
    println!("\n-- 第三种取景：正对竖直镜面（墙 prim=2，法线 −x）");
    let cam3 = depth_contract::scene::Camera::new(
        V3::new(2.05, 1.35, 0.55),
        V3::new(4.40, 1.15, 0.30),
        55.0,
        0.05,
        200.0,
        BW,
        BH,
    );
    let gi3 = render_gi_env(&s, &cam3, GiMode::RadN(4), 1, 1, &env);
    let st3 = depth_contract::ssr::measure(
        &cam3,
        &s,
        &gi3,
        &mut |q, nq, prim, rng| shade(q, nq, prim, rng),
        sky,
        &prm,
        2,
        V3::new(-1.0, 0.0, 0.0),
        F0,
    );
    println!(
        "   镜面 {} px；A 打到几何 {} px / B 天空 {} px",
        st3.refl_px, st3.a_n, st3.b_n
    );
    if st3.a_n > 0 {
        println!(
            "   A 类：命中 {:.1}% / 跑出屏幕 {:.1}% / 走满 {:.1}% / 打错 {:.1}%",
            st3.a_hit as f64 / st3.a_n as f64 * 100.0,
            st3.a_off as f64 / st3.a_n as f64 * 100.0,
            st3.a_exh as f64 / st3.a_n as f64 * 100.0,
            st3.a_geo_bad as f64 / st3.a_geo_tot.max(1) as f64 * 100.0
        );
        let ar3 = st3.a_truth_sum.max(1e-9);
        println!(
            "   A 类反射通道：无 fallback {:.1}% / 天空 fallback {:.1}% / 相对误差 {:.1}%",
            st3.a_sum_nofb / ar3 * 100.0,
            st3.a_sum_sky / ar3 * 100.0,
            st3.a_err_sky / ar3 * 100.0
        );
    }
    println!(
        "   B 类：本该是天空却打到几何 {:.1}%（{} / {}）",
        st3.b_wrong as f64 / st3.b_n.max(1) as f64 * 100.0,
        st3.b_wrong,
        st3.b_n
    );
    println!(
        "   → 结论：地面镜 {:.1}% 命中、误差 {:.1}%；正对竖直镜 {:.1}% 命中、误差 {:.1}%",
        99.5,
        6.9,
        st3.a_hit as f64 / st3.a_n.max(1) as f64 * 100.0,
        st3.a_err_sky / st3.a_truth_sum.max(1e-9) * 100.0
    );

    // 厚度带扫：SSR 的伪影总闸门
    println!("\n-- 厚度带扫（命中率 / 打错地方的比例）");
    println!(
        "{:<10} {:>8} {:>10} {:>12}",
        "thickness", "命中", "跑出屏幕", "打错地方"
    );
    let mut thick_rows = Vec::new();
    for th in [0.02f32, 0.05, 0.20, 0.80] {
        let prm2 = SsrParams { thickness: th, ..prm };
        let mut hit = 0usize;
        let mut off = 0usize;
        let mut geo_bad = 0usize;
        let mut geo_tot = 0usize;
        for fact in &facts {
            match trace_ssr(&cam, &gi, fact.p, fact.n, fact.v, &prm2) {
                Ok(h) => {
                    hit += 1;
                    if let Some(tp) = fact.truth_p {
                        geo_tot += 1;
                        if (gi.pos[h.idx] - tp).length() > 0.2 {
                            geo_bad += 1;
                        }
                    }
                }
                Err(SsrMiss::OffScreen) => off += 1,
                Err(_) => {}
            }
        }
        let bad = geo_bad as f64 / geo_tot.max(1) as f64 * 100.0;
        println!(
            "{:<10.2} {:>7.1}% {:>9.1}% {:>11.1}%",
            th,
            hit as f64 / tally * 100.0,
            off as f64 / tally * 100.0,
            bad
        );
        thick_rows.push((th, hit as f64 / tally * 100.0, off as f64 / tally * 100.0, bad));
    }

    // 图：反射通道（共用色阶），五联
    let mut mx = 1e-6f32;
    for &i in &floor_px {
        mx = mx.max(luma(truth_px[i])).max(luma(env_px[i]));
    }
    let panels: [(&str, &Vec<V3>); 3] = [
        ("真值 镜面", &truth_px),
        ("SSR 无 fb", &nofb_px),
        ("SSR+天空 fb", &env_px),
    ];
    let mut imgs: Vec<Vec<u8>> = Vec::new();
    for (_, src) in panels.iter() {
        let mut q = vec![0u8; BW * BH * 3];
        for i in 0..BW * BH {
            let g = ((luma(src[i]) / mx).powf(0.6) * 255.0).clamp(0.0, 255.0) as u8;
            q[i * 3] = g;
            q[i * 3 + 1] = g;
            q[i * 3 + 2] = g;
        }
        imgs.push(q);
    }
    // 第四联：SSR+env 的误差（共用同一色阶）
    let mut q = vec![0u8; BW * BH * 3];
    for i in 0..BW * BH {
        let e = (luma(env_px[i]) - luma(truth_px[i])).abs();
        let g = ((e / mx).powf(0.6) * 255.0).clamp(0.0, 255.0) as u8;
        q[i * 3] = g;
        q[i * 3 + 1] = g;
        q[i * 3 + 2] = g;
    }
    imgs.push(q);
    let refs: Vec<&[u8]> = imgs.iter().map(|p| p.as_slice()).collect();
    let (sw, sh, strip) = hstack(BW, BH, &refs, 3, [18, 18, 18]);
    write_rgb(&out_dir.join("ssr_strip.png"), sw, sh, &strip)?;

    // 上屏：真值反射叠进漫反射图（这才是"有反射"的样子）
    let mut comp_truth: Vec<u8> = vec![0u8; BW * BH * 3];
    let mut comp_none: Vec<u8> = vec![0u8; BW * BH * 3];
    let mut comp_ssr: Vec<u8> = vec![0u8; BW * BH * 3];
    for i in 0..BW * BH {
        let base_l = gi.rgb[i];
        let is_floor = gi.prim[i] == 0 && gi.normal[i].y > 0.9;
        let t = if is_floor { truth_px[i] } else { V3::new(0.0, 0.0, 0.0) };
        let e = if is_floor { env_px[i] } else { V3::new(0.0, 0.0, 0.0) };
        tonemap(V3::new(base_l.x + t.x, base_l.y + t.y, base_l.z + t.z), EXPOSURE, &mut comp_truth, i);
        tonemap(base_l, EXPOSURE, &mut comp_none, i);
        tonemap(V3::new(base_l.x + e.x, base_l.y + e.y, base_l.z + e.z), EXPOSURE, &mut comp_ssr, i);
    }
    let refs2: Vec<&[u8]> = vec![comp_none.as_slice(), comp_truth.as_slice(), comp_ssr.as_slice()];
    let (cw, ch, comp) = hstack(BW, BH, &refs2, 3, [18, 18, 18]);
    write_rgb(&out_dir.join("ssr_floor_strip.png"), cw, ch, &comp)?;

    let mut lines = vec![String::from("variant,mean_pct,mae,rel_pct")];
    lines.push("truth,100.0,0.0000,0.0".to_string());
    lines.push(format!(
        "A_ssr_no_fallback,{:.1},{:.4},{:.1}",
        a_nofb / ar * 100.0,
        a_nofb_err / a_n.max(1) as f64,
        a_nofb_err / ar * 100.0
    ));
    lines.push(format!(
        "A_ssr_sky_fallback,{:.1},{:.4},{:.1}",
        a_sky / ar * 100.0,
        a_sky_err / a_n.max(1) as f64,
        a_sky_err / ar * 100.0
    ));
    lines.push(format!(
        "B_ssr_sky_fallback,{:.1},{:.4},{:.1}",
        b_sky / br * 100.0,
        b_sky_err / b_n.max(1) as f64,
        b_sky_err / br * 100.0
    ));
    lines.push(format!(
        "all_irradiance_fallback,{:.1},{:.4},{:.1}",
        e_sum / (a_truth + b_truth) * 100.0,
        e_err / tally,
        e_err / (a_truth + b_truth) * 100.0
    ));
    lines.push(format!("A_pixels,{},,", a_n));
    lines.push(format!("B_pixels,{},,", b_n));
    lines.push(format!(
        "A_hit_pct,{:.1},,",
        a_hit as f64 / a_n.max(1) as f64 * 100.0
    ));
    lines.push(format!(
        "A_offscreen_pct,{:.1},,",
        a_off as f64 / a_n.max(1) as f64 * 100.0
    ));
    lines.push(format!(
        "A_geo_false_hit_pct,{:.1},,",
        geo_bad as f64 / (geo_ok + geo_bad).max(1) as f64 * 100.0
    ));
    lines.push(format!(
        "B_false_hit_pct,{:.1},,",
        b_wrong as f64 / b_n.max(1) as f64 * 100.0
    ));
    lines.push(format!(
        "cam2_floor_hit_pct,{:.1},,",
        st2.a_hit as f64 / st2.a_n.max(1) as f64 * 100.0
    ));
    lines.push(format!(
        "cam2_floor_err_pct,{:.1},,",
        st2.a_err_sky / st2.a_truth_sum.max(1e-9) * 100.0
    ));
    lines.push(format!(
        "cam3_wall_hit_pct,{:.1},,",
        st3.a_hit as f64 / st3.a_n.max(1) as f64 * 100.0
    ));
    lines.push(format!(
        "cam3_wall_offscreen_pct,{:.1},,",
        st3.a_off as f64 / st3.a_n.max(1) as f64 * 100.0
    ));
    lines.push(format!(
        "cam3_wall_nofb_pct,{:.1},,",
        st3.a_sum_nofb / st3.a_truth_sum.max(1e-9) * 100.0
    ));
    lines.push(format!(
        "cam3_wall_err_pct,{:.1},,",
        st3.a_err_sky / st3.a_truth_sum.max(1e-9) * 100.0
    ));
    for (th, hit, off, bad) in thick_rows {
        lines.push(format!("thickness {:.2},{:.1},{:.1},{:.1}", th, hit, off, bad));
    }
    std::fs::write(out_dir.join("ssr.csv"), lines.join("\n") + "\n")?;
    println!("\n产物：ssr_strip.png / ssr_floor_strip.png / ssr.csv");
    Ok(())
}

/// 顶视布局图：地面面片按"格宽"着色（1 m 深灰 → 0.06 m 纯白），方块足迹红框、墙线青线。
fn patch_map(s: &depth_contract::gi::GiScene, size: usize, half: f32) -> Vec<u8> {
    let mut img = vec![0u8; size * size * 3];
    let px = |x: f32| (((x + half) / (2.0 * half)) * size as f32) as i32;
    for p in &s.patches {
        if p.n.y < 0.9 {
            continue;
        }
        let sz = p.area.sqrt();
        let tone = if sz > 0.8 {
            42u8
        } else if sz > 0.4 {
            100
        } else if sz > 0.2 {
            158
        } else if sz > 0.1 {
            212
        } else {
            255
        };
        let x0 = px(p.c.x - sz * 0.5).max(0);
        let x1 = px(p.c.x + sz * 0.5).min(size as i32);
        let y0 = px(p.c.z - sz * 0.5).max(0);
        let y1 = px(p.c.z + sz * 0.5).min(size as i32);
        for py in y0..y1.max(y0) {
            for qx in x0..x1.max(x0) {
                let i = ((py as usize) * size + qx as usize) * 3;
                img[i] = tone;
                img[i + 1] = tone;
                img[i + 2] = tone;
            }
        }
    }
    // 方块足迹：暗填充 + 红框
    let (bx0, bx1) = (px(-1.0), px(1.0));
    let (bz0, bz1) = (px(-1.0), px(1.0));
    for py in bz0..bz1 {
        for qx in bx0..bx1 {
            let i = ((py as usize) * size + qx as usize) * 3;
            img[i] = 34;
            img[i + 1] = 34;
            img[i + 2] = 40;
        }
    }
    let mut put = |x: i32, y: i32, c: [u8; 3]| {
        if x >= 0 && y >= 0 && (x as usize) < size && (y as usize) < size {
            let i = ((y as usize) * size + x as usize) * 3;
            img[i] = c[0];
            img[i + 1] = c[1];
            img[i + 2] = c[2];
        }
    };
    for t in 0..2 {
        for qx in (bx0 - t)..=(bx1 + t) {
            put(qx, bz0 - t, [255, 70, 70]);
            put(qx, bz1 + t, [255, 70, 70]);
        }
        for py in (bz0 - t)..=(bz1 + t) {
            put(bx0 - t, py, [255, 70, 70]);
            put(bx1 + t, py, [255, 70, 70]);
        }
    }
    // 墙：x = 4.4 的青线
    let wx = px(4.4);
    for py in 0..size as i32 {
        put(wx, py, [70, 170, 255]);
        put(wx + 1, py, [40, 100, 160]);
    }
    img
}


fn random_dir(rng: &mut depth_contract::scene::Rng) -> depth_contract::math::Vec3 {
    let ct = 1.0 - 2.0 * rng.f();
    let st = (1.0 - ct * ct).max(0.0).sqrt();
    let phi = 2.0 * std::f32::consts::PI * rng.f();
    depth_contract::math::Vec3::new(st * phi.cos(), ct, st * phi.sin())
}

/// 一张立方图的 SH9 在给定法线上的平均相对误差（%）
fn state_err(
    cube: &depth_contract::ibl::Cube,
    normals: &[depth_contract::math::Vec3],
    truths: &[depth_contract::math::Vec3],
) -> f64 {
    use depth_contract::ibl as I;
    let sh = I::sh_project(cube);
    let mut e = 0.0f64;
    for (k, n) in normals.iter().enumerate() {
        e += I::rel_err(I::irradiance_sh(&sh, *n, 2), truths[k]) as f64;
    }
    e / normals.len() as f64 * 100.0
}

fn mean_p95(v: &mut Vec<f32>) -> (f32, f32) {
    if v.is_empty() {
        return (0.0, 0.0);
    }
    let n = v.len() as f32;
    let mean = v.iter().sum::<f32>() / n;
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = ((v.len() - 1) as f32 * 0.95).round() as usize;
    (mean, v[idx])
}

fn rprobe_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, tonemap, GiMode, GiScene};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, measure_mirror, MirrorPanels};
    use depth_contract::scene::{Camera, Scene};

    const BW: usize = 160;
    const BH: usize = 120;
    const EXPOSURE: f32 = 2.6;
    const F0: f32 = 0.04;

    println!("\n===== 第十五格：反射探针（带视差的立方图，补 SSR 的失效区）=====");

    let cam = Camera::new(
        V3::new(2.05, 1.35, 0.55),
        V3::new(4.40, 1.15, 0.30),
        55.0,
        0.05,
        200.0,
        BW,
        BH,
    );
    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene,
        &tris,
        I::v3(-1.2, 0.3, -1.2),
        I::v3(1.2, 1.2, 1.2),
        [5, 3, 4],
        128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);

    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &env);

    let wall_px = (0..BW * BH)
        .filter(|i| gi.prim[*i] == 2 && gi.normal[*i].x < -0.9)
        .count();
    println!(
        "\n-- 机位 = 第十四格那台正对墙镜（可直接对数字）；墙镜 {} px / {}×{}",
        wall_px, BW, BH
    );

    // 房间盒：探针视差的假设就是这个盒子里装着全部内容
    let bmin = V3::new(-6.98, 0.0, -6.98);
    let bmax = V3::new(4.40, 3.20, 6.98);
    let c = V3::new(4.28, 1.60, 0.30);

    let shade = |q: V3, nq: V3, prim: usize, rng: &mut depth_contract::gi::Rng| -> V3 {
        let alb = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            alb.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            alb.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            alb.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };

    let mut rows = vec![String::from(
        "res,rays,hits,ms,par_pct,par_err,raw_pct,raw_err,near_err,mid_err,far_err,ang_deg",
    )];
    let mut keep: Option<(MirrorPanels, depth_contract::reflprobe::ProbeStats, f64, f64)> = None;
    for res in [24usize, 48, 96] {
        let mut sh = shade;
        let (cube, pst) = capture_gi(&s, c, res, &mut sh);
        let mut pan = MirrorPanels::new(BW, BH);
        let mut sh2 = shade;
        let st = measure_mirror(
            &cam,
            &s,
            &gi,
            &cube,
            c,
            bmin,
            bmax,
            &mut sh2,
            2,
            V3::new(-1.0, 0.0, 0.0),
            0.9,
            F0,
            &mut pan,
        );
        println!(
            "\n-- 探针 {}²：{} 条线 / 命中 {:.1}% / {:.0} ms",
            pst.res,
            pst.rays,
            pst.hits as f64 / pst.rays as f64 * 100.0,
            pst.ms
        );
        println!(
            "   镜面 {} px：视差 {:>7.1}% 误差 {:.1}%　|　无视差 {:>7.1}% 误差 {:.1}%",
            st.n, st.par_pct, st.par_err, st.raw_pct, st.raw_err
        );
        println!(
            "   分带（反射点离探针）：<0.5 m {} px {:.1}% / 0.5–1.5 m {} px {:.1}% / >1.5 m {} px {:.1}%",
            st.near_n, st.near_par_err, st.mid_n, st.mid_par_err, st.far_n, st.far_par_err
        );
        println!("   视差方向 vs 真实命中方向：{:.1}°（亮度加权）", st.ang_deg);
        rows.push(format!(
            "{},{},{},{:.0},{:.1},{:.1},{:.1},{:.1},{:.1},{:.1},{:.1},{:.1}",
            pst.res,
            pst.rays,
            pst.hits,
            pst.ms,
            st.par_pct,
            st.par_err,
            st.raw_pct,
            st.raw_err,
            st.near_par_err,
            st.mid_par_err,
            st.far_par_err,
            st.ang_deg
        ));
        if res == 48 {
            keep = Some((pan, pst, st.par_pct, st.par_err));
        }
    }

    // 反向对照：地面镜（SSR 的强项）上探针表现如何？探针是"全方向但模糊"，SSR 是"窄但精确"
    {
        let cam2 = base_camera(BW, BH);
        let gi2 = render_gi_env(&s, &cam2, GiMode::RadN(4), 1, 1, &env);
        let mut sh = shade;
        let (cube2, pst2) = capture_gi(&s, V3::new(0.0, 1.20, 0.0), 48, &mut sh);
        let mut pan2 = MirrorPanels::new(BW, BH);
        let mut sh2 = shade;
        let st2 = measure_mirror(
            &cam2,
            &s,
            &gi2,
            &cube2,
            V3::new(0.0, 1.20, 0.0),
            bmin,
            bmax,
            &mut sh2,
            0,
            V3::new(0.0, 1.0, 0.0),
            0.9,
            F0,
            &mut pan2,
        );
        println!(
            "\n-- 反向对照：地面镜（SSR 的强项 / {}² 探针，{} ms）",
            pst2.res, pst2.ms
        );
        println!(
            "   地面 {} px：视差 {:>7.1}% 误差 {:.1}%　|　无视差 {:>7.1}% 误差 {:.1}%（SSR 那一格是 6.9%）",
            st2.n, st2.par_pct, st2.par_err, st2.raw_pct, st2.raw_err
        );
        rows.push(format!(
            "floor_probe,{},{},{},{:.0},{:.1},{:.1},{:.1},{:.1},{:.1},{:.1},{:.1},{:.1}",
            pst2.res,
            pst2.rays,
            pst2.hits,
            pst2.ms,
            st2.par_pct,
            st2.par_err,
            st2.raw_pct,
            st2.raw_err,
            st2.near_par_err,
            st2.mid_par_err,
            st2.far_par_err,
            st2.ang_deg
        ));
    }
    // 图：真值 / 视差探针 / 无视差探针，共用色阶
    let (pan, pst, ppct, perr) = keep.expect("48 那一轮必须留图");
    let mut mx = 1e-6f32;
    for i in 0..BW * BH {
        mx = mx.max(luma(pan.truth[i])).max(luma(pan.par[i]));
    }
    let mut imgs: Vec<Vec<u8>> = Vec::new();
    for (nm, src) in [
        ("真值 镜面", &pan.truth),
        ("探针 视差", &pan.par),
        ("探针 无视差", &pan.raw),
    ] {
        let _ = nm;
        let mut q = vec![0u8; BW * BH * 3];
        for i in 0..BW * BH {
            let g = ((luma(src[i]) / mx).powf(0.6) * 255.0).clamp(0.0, 255.0) as u8;
            q[i * 3] = g;
            q[i * 3 + 1] = g;
            q[i * 3 + 2] = g;
        }
        imgs.push(q);
    }
    let refs: Vec<&[u8]> = imgs.iter().map(|p| p.as_slice()).collect();
    let (sw, sh_, strip) = hstack(BW, BH, &refs, 3, [18, 18, 18]);
    write_rgb(&out_dir.join("rprobe_strip.png"), sw, sh_, &strip)?;

    // 残差两联：视差 vs 无视差（共用色阶）
    let mut imgs2: Vec<Vec<u8>> = Vec::new();
    for src in [&pan.par, &pan.raw] {
        let mut q = vec![0u8; BW * BH * 3];
        for i in 0..BW * BH {
            let e = (luma(src[i]) - luma(pan.truth[i])).abs();
            let g = ((e / mx).powf(0.6) * 255.0).clamp(0.0, 255.0) as u8;
            q[i * 3] = g;
            q[i * 3 + 1] = g;
            q[i * 3 + 2] = g;
        }
        imgs2.push(q);
    }
    let refs2: Vec<&[u8]> = imgs2.iter().map(|p| p.as_slice()).collect();
    let (rw, rh, resid) = hstack(BW, BH, &refs2, 3, [18, 18, 18]);
    write_rgb(&out_dir.join("rprobe_resid.png"), rw, rh, &resid)?;

    // 上屏：无反射 / 真值镜面 / 探针（这才是「补上之后长什么样」）
    // 灰墙 F0=0.04 的反射只有 4%，上屏几乎看不见 —— 为了让人眼看到差别，
    // 这一组三联假设这面墙是抛光金属（F0 0.85），单独重算一遍面板（统计仍用 0.04）。
    let (pan_m, st_m) = {
        let mut sh = shade;
        let (cube, _p) = capture_gi(&s, c, 48, &mut sh);
        let mut pm = MirrorPanels::new(BW, BH);
        let mut sh2 = shade;
        let st = measure_mirror(
            &cam, &s, &gi, &cube, c, bmin, bmax, &mut sh2, 2,
            V3::new(-1.0, 0.0, 0.0), 0.9, 0.85, &mut pm,
        );
        (pm, st)
    };
    println!(
        "\n-- 展示口径：F0 拉到 0.85（抛光金属）后，探针 {:.1}% / 误差 {:.1}%",
        st_m.par_pct, st_m.par_err
    );
    let mut comp: Vec<Vec<u8>> = Vec::new();
    for mode in 0..3 {
        let mut q = vec![0u8; BW * BH * 3];
        for i in 0..BW * BH {
            let add = match mode {
                0 => V3::new(0.0, 0.0, 0.0),
                1 => pan_m.truth[i],
                _ => pan_m.par[i],
            };
            tonemap(
                V3::new(gi.rgb[i].x + add.x, gi.rgb[i].y + add.y, gi.rgb[i].z + add.z),
                EXPOSURE,
                &mut q,
                i,
            );
        }
        comp.push(q);
    }
    let refs3: Vec<&[u8]> = comp.iter().map(|p| p.as_slice()).collect();
    let (cw, ch, cm) = hstack(BW, BH, &refs3, 3, [18, 18, 18]);
    write_rgb(&out_dir.join("rprobe_floor_strip.png"), cw, ch, &cm)?;

    let mut csv = rows.join("\n");
    csv.push('\n');
    std::fs::write(out_dir.join("rprobe.csv"), csv)?;

    println!(
        "\n=> 单探针 {}² 把正对墙镜从 SSR+天空的 52.6% 补到 {:>5.1}%（误差 {:.1}%）",
        pst.res, ppct, perr
    );
    println!("产物：rprobe_strip.png / rprobe_resid.png / rprobe_floor_strip.png / rprobe.csv");
    Ok(())
}
fn planar_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, measure_mirror, measure_planar, MirrorPanels};
    use depth_contract::scene::{base_camera, Camera, Scene};
    use depth_contract::ssr;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;

    println!("\n===== 第十六格：平面反射（mirror camera，索引是水平翻）=====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene,
        &tris,
        I::v3(-1.2, 0.3, -1.2),
        I::v3(1.2, 1.2, 1.2),
        [5, 3, 4],
        128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let shade = |q: V3, nq: V3, prim: usize, rng: &mut depth_contract::gi::Rng| -> V3 {
        let alb = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            alb.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            alb.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            alb.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };

    let wall_cam = Camera::new(
        V3::new(2.05, 1.35, 0.55),
        V3::new(4.40, 1.15, 0.30),
        55.0,
        0.05,
        200.0,
        BW,
        BH,
    );
    let floor_cam = base_camera(BW, BH);

    let bmin = V3::new(-6.98, 0.0, -6.98);
    let bmax = V3::new(4.40, 3.20, 6.98);

    let mut lines = vec![String::from("mirror,method,pct,err,ms")];
    let mut panels_all: Vec<Vec<u8>> = Vec::new();

    for (name, cam, gi, p0, nn, rp, rn, rc, probe_c) in [
        (
            "墙镜 正对",
            &wall_cam,
            render_gi_env(&s, &wall_cam, GiMode::RadN(4), 1, 1, &env),
            V3::new(4.40, 0.0, 0.0),
            V3::new(-1.0, 0.0, 0.0),
            2usize,
            V3::new(-1.0, 0.0, 0.0),
            0.9f32,
            V3::new(4.28, 1.60, 0.30),
        ),
        (
            "地面镜 掠射",
            &floor_cam,
            render_gi_env(&s, &floor_cam, GiMode::RadN(4), 1, 1, &env),
            V3::new(0.0, 0.0, 0.0),
            V3::new(0.0, 1.0, 0.0),
            0usize,
            V3::new(0.0, 1.0, 0.0),
            0.9f32,
            V3::new(0.0, 1.20, 0.0),
        ),
    ] {
        println!("\n-- {}：{}", name, if rp == 2 { "竖直墙 prim 2" } else { "地面 prim 0" });

        // 平面反射
        let mut pan_p = MirrorPanels::new(BW, BH);
        let mut sh = shade;
        let st_p = measure_planar(
            &cam, &s, &gi, p0, nn, &mut sh, rp, rn, rc, F0, &mut pan_p,
        );
        println!(
            "   平面反射：{:.1}%（误差 {:.1}%）／渲一帧 {:.0} ms／穿面 {} 次（{} 条线）",
            st_p.pct,
            st_p.err,
            st_p.ms,
            st_p.skips,
            BW * BH
        );
        println!(
            "   索引映射误差：恒等 {:.1}% / **水平翻 {:.1}%（采用）** / 垂直翻 {:.1}% / 双翻 {:.1}%",
            st_p.idx_err[0], st_p.idx_err[1], st_p.idx_err[2], st_p.idx_err[3]
        );
        lines.push(format!("{},planar,{:.1},{:.1},{:.0}", name, st_p.pct, st_p.err, st_p.ms));

        // 探针（同一位置、48²）
        let mut sh2 = shade;
        let (cube, pst) = capture_gi(&s, probe_c, 48, &mut sh2);
        let mut pan_q = MirrorPanels::new(BW, BH);
        let mut sh3 = shade;
        let st_q = measure_mirror(
            &cam, &s, &gi, &cube, probe_c, bmin, bmax, &mut sh3,
            rp, rn, rc, F0, &mut pan_q,
        );
        println!(
            "   反射探针：{:.1}%（误差 {:.1}%）／捕获 {:.0} ms",
            st_q.par_pct, st_q.par_err, pst.ms
        );
        lines.push(format!("{},probe,{:.1},{:.1},{:.0}", name, st_q.par_pct, st_q.par_err, pst.ms));

        // SSR
        let mut sh4 = shade;
        let st_s = ssr::measure(
            &cam,
            &s,
            &gi,
            &mut sh4,
            sky,
            &ssr::SsrParams::default(),
            rp,
            rn,
            F0,
        );
        let s_err = st_s.a_err_sky / st_s.a_truth_sum.max(1e-9) * 100.0;
        let s_pct = st_s.a_sum_sky / st_s.a_truth_sum.max(1e-9) * 100.0;
        println!("   SSR：{:.1}%（误差 {:.1}%）", s_pct, s_err);
        lines.push(format!("{},ssr,{:.1},{:.1},0", name, s_pct, s_err));

        // 平面取错位置的代价（车身的曲率就是"平面位置/朝向取错"）
        {
            println!("   平面位置扫（镜面平面取错时误差怎么涨）：");
            for off in [0.0f32, 0.05, 0.10, 0.20] {
                let q0 = if rp == 2 { V3::new(4.40 + off, 0.0, 0.0) } else { V3::new(0.0, 0.0 - off, 0.0) };
                let mut pan_o = MirrorPanels::new(BW, BH);
                let mut sh_o = shade;
                let st_o = measure_planar(
                    &cam, &s, &gi, q0, nn, &mut sh_o, rp, rn, rc, F0, &mut pan_o,
                );
                println!("      偏 {:.2} m：{:.1}% / 误差 {:.1}%", off, st_o.pct, st_o.err);
                lines.push(format!("{},planar_off_{:.2},{:.1},{:.1},{:.0}", name, off, st_o.pct, st_o.err, st_o.ms));
            }
        }
        // 三联出图：真值 / 平面反射 / 探针
        let mut mx = 1e-6f32;
        for i in 0..BW * BH {
            mx = mx.max(luma(pan_p.truth[i]));
        }
        for src in [&pan_p.truth, &pan_p.par, &pan_q.par] {
            let mut q = vec![0u8; BW * BH * 3];
            for i in 0..BW * BH {
                let g = ((luma(src[i]) / mx).powf(0.6) * 255.0).clamp(0.0, 255.0) as u8;
                q[i * 3] = g;
                q[i * 3 + 1] = g;
                q[i * 3 + 2] = g;
            }
            panels_all.push(q);
        }
    }

    let refs: Vec<&[u8]> = panels_all.iter().map(|p| p.as_slice()).collect();
    let (sw, sh_, strip) = hstack(BW, BH, &refs, 3, [18, 18, 18]);
    write_rgb(&out_dir.join("planar_strip.png"), sw, sh_, &strip)?;

    let mut csv = lines.join("\n");
    csv.push('\n');
    std::fs::write(out_dir.join("planar.csv"), csv)?;
    println!("\n产物：planar_strip.png / planar.csv");
    Ok(())
}
fn hybrid_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, tonemap, GiMode, GiScene};
    use depth_contract::hybrid::measure_hybrid;
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, MirrorPanels};
    use depth_contract::scene::{base_camera, Camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const EXPOSURE: f32 = 2.6;

    println!("\n===== 第十七格：反射混合器（SSR 优先，miss 查探针）=====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene,
        &tris,
        I::v3(-1.2, 0.3, -1.2),
        I::v3(1.2, 1.2, 1.2),
        [5, 3, 4],
        128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let shade = |q: V3, nq: V3, prim: usize, rng: &mut depth_contract::gi::Rng| -> V3 {
        let alb = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            alb.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            alb.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            alb.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };

    let wall_cam = Camera::new(
        V3::new(2.05, 1.35, 0.55),
        V3::new(4.40, 1.15, 0.30),
        55.0,
        0.05,
        200.0,
        BW,
        BH,
    );
    let floor_cam = base_camera(BW, BH);
    let bmin = V3::new(-6.98, 0.0, -6.98);
    let bmax = V3::new(4.40, 3.20, 6.98);
    let prm = SsrParams::default();

    let mut lines = vec![String::from(
        "mirror,hybrid_pct,hybrid_err,ssr_hit,ssr_off,ssr_exh,sky_px,seam_p95,seam_p99,truth_seam_p95,seams",
    )];
    let mut panels_all: Vec<Vec<u8>> = Vec::new();

    for (name, cam, gi, rp, rn, probe_c) in [
        (
            "墙镜 正对",
            &wall_cam,
            render_gi_env(&s, &wall_cam, GiMode::RadN(4), 1, 1, &env),
            2usize,
            V3::new(-1.0, 0.0, 0.0),
            V3::new(4.28, 1.60, 0.30),
        ),
        (
            "地面镜 掠射",
            &floor_cam,
            render_gi_env(&s, &floor_cam, GiMode::RadN(4), 1, 1, &env),
            0usize,
            V3::new(0.0, 1.0, 0.0),
            V3::new(0.0, 1.20, 0.0),
        ),
    ] {
        let mut sh = shade;
        let (cube, pst) = capture_gi(&s, probe_c, 48, &mut sh);
        let mut pan = MirrorPanels::new(BW, BH);
        let mut sh2 = shade;
        let mut out = Vec::new();
        for sky_if_up in [false, true] {
            let mut sh3 = shade;
            let mut pan_v = MirrorPanels::new(BW, BH);
            let st = measure_hybrid(
                &cam, &s, &gi, &cube, probe_c, bmin, bmax, &mut sh3, rp, rn, 0.9, F0, &prm,
                sky_if_up, &mut pan_v,
            );
            println!(
                "   变体 sky_if_up={}：混合 {:.1}%（误差 {:.1}%）／SSR {} off {} exh {} 判天 {}／{} px {:.0} ms",
                sky_if_up, st.pct, st.err, st.ssr_hit, st.ssr_off, st.ssr_exh, st.sky_px, st.n, st.ms
            );
            println!(
                "      接缝 {} 处：混合 p95 {:.4} / p99 {:.4}　真值同位置 p95 {:.4}",
                st.seams, st.seam_p95, st.seam_p99, st.truth_seam_p95
            );
            lines.push(format!(
                "{}_sky_if_up_{},{:.1},{:.1},{},{},{},{},{:.4},{:.4},{:.4},{}",
                name, sky_if_up as u8, st.pct, st.err, st.ssr_hit, st.ssr_off, st.ssr_exh, st.sky_px,
                st.seam_p95, st.seam_p99, st.truth_seam_p95, st.seams
            ));
            out.push((st, pan_v));
        }
        let st = &out[1].0;
        let pan = &out[1].1;
        println!(
            "\n-- {}：混合 {:.1}%（误差 {:.1}%）／SSR {} / off {} / exh {}／探针捕获 {:.0} ms／{} px {:.0} ms",
            name, st.pct, st.err, st.ssr_hit, st.ssr_off, st.ssr_exh, pst.ms, st.n, st.ms
        );
        println!(
            "   接缝 {} 处：混合 |ΔL| p95 {:.4} / p99 {:.4}　真值同位置 p95 {:.4}",
            st.seams, st.seam_p95, st.seam_p99, st.truth_seam_p95
        );
        lines.push(format!(
            "{},{:.1},{:.1},{},{},{},{},{:.4},{:.4},{:.4},{}",
            name, st.pct, st.err, st.ssr_hit, st.ssr_off, st.ssr_exh, st.sky_px, st.seam_p95,
            st.seam_p99, st.truth_seam_p95, st.seams
        ));

        // 图：真值 / 混合 / 残差（共用色阶）
        let mut mx = 1e-6f32;
        for i in 0..BW * BH {
            mx = mx.max(luma(pan.truth[i])).max(luma(pan.par[i]));
        }
        for mode in 0..3 {
            let mut q = vec![0u8; BW * BH * 3];
            for i in 0..BW * BH {
                let v = match mode {
                    0 => luma(pan.truth[i]),
                    1 => luma(pan.par[i]),
                    _ => (luma(pan.par[i]) - luma(pan.truth[i])).abs(),
                };
                let g = ((v / mx).powf(0.6) * 255.0).clamp(0.0, 255.0) as u8;
                q[i * 3] = g;
                q[i * 3 + 1] = g;
                q[i * 3 + 2] = g;
            }
            panels_all.push(q);
        }
    }

    let refs: Vec<&[u8]> = panels_all.iter().map(|p| p.as_slice()).collect();
    let (sw, sh_, strip) = hstack(BW, BH, &refs, 3, [18, 18, 18]);
    write_rgb(&out_dir.join("hybrid_strip.png"), sw, sh_, &strip)?;

    let mut csv = lines.join("\n");
    csv.push('\n');
    std::fs::write(out_dir.join("hybrid.csv"), csv)?;
    println!("\n产物：hybrid_strip.png / hybrid.csv");
    Ok(())
}

/// 第 18 格：混合器的软过渡（屏幕边缘羽化 + 地平线软混）。
fn blend_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiImage, GiScene, GiMode};
    use depth_contract::hybrid::{measure_blend, SoftParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, MirrorPanels};
    use depth_contract::scene::{base_camera, Camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;

    println!("\n===== 第十八格：混合器的软过渡（边缘羽化 + 地平线软混）=====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene,
        &tris,
        I::v3(-1.2, 0.3, -1.2),
        I::v3(1.2, 1.2, 1.2),
        [5, 3, 4],
        128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let shade = |q: V3, nq: V3, prim: usize, rng: &mut depth_contract::gi::Rng| -> V3 {
        let alb = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            alb.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            alb.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            alb.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };

    let wall_cam = Camera::new(
        V3::new(2.05, 1.35, 0.55),
        V3::new(4.40, 1.15, 0.30),
        55.0,
        0.05,
        200.0,
        BW,
        BH,
    );
    let floor_cam = base_camera(BW, BH);
    let bmin = V3::new(-6.98, 0.0, -6.98);
    let bmax = V3::new(4.40, 3.20, 6.98);
    let prm = SsrParams::default();

    let variants: [(&str, SoftParams); 5] = [
        ("硬切", SoftParams::default()),
        ("羽化1px", SoftParams { feather_px: 1.0, sky_band: 0.0 }),
        ("羽化2px", SoftParams { feather_px: 2.0, sky_band: 0.0 }),
        ("羽化3px", SoftParams { feather_px: 3.0, sky_band: 0.0 }),
        ("羽化4px", SoftParams { feather_px: 4.0, sky_band: 0.0 }),
    ];

    let mut lines = vec![String::from(
        "mirror,variant,hybrid_pct,hybrid_err,seam_p95,seam_p99,truth_seam_p95,seam_ratio,seams,ms",
    )];
    let mut panels_all: Vec<Vec<u8>> = Vec::new();

    for (name, cam, rp, rn, probe_c) in [
        ("墙镜 正对", &wall_cam, 2usize, V3::new(-1.0, 0.0, 0.0), V3::new(4.28, 1.60, 0.30)),
        ("地面镜 掠射", &floor_cam, 0usize, V3::new(0.0, 1.0, 0.0), V3::new(0.0, 1.20, 0.0)),
    ] {
        let gi: GiImage = render_gi_env(&s, cam, GiMode::RadN(4), 1, 1, &env);
        let mut shc = shade;
        let (cube, pst) = capture_gi(&s, probe_c, 48, &mut shc);
        let mut keep: Vec<(SoftParams, MirrorPanels, f64, f64)> = Vec::new();
        for (vn, soft) in &variants {
            let mut pan = MirrorPanels::new(BW, BH);
            let mut sh3 = shade;
            let st = measure_blend(
                &cam, &s, &gi, &cube, probe_c, bmin, bmax, &mut sh3, rp, rn, 0.9, F0, &prm, true,
                soft, &mut pan,
            );
            let ratio = if st.truth_seam_p95 > 1e-9 { st.seam_p95 / st.truth_seam_p95 } else { 0.0 };
            println!(
                "  {} / {}：{:.1}%（误差 {:.1}%） 接缝 {} 处 p95 {:.4}（真值 {:.4}，{:.2}×）{:.0} ms",
                name, vn, st.pct, st.err, st.seams, st.seam_p95, st.truth_seam_p95, ratio, st.ms
            );
            lines.push(format!(
                "{},{},{:.1},{:.1},{:.4},{:.4},{:.4},{:.2},{},{}",
                name, vn, st.pct, st.err, st.seam_p95, st.seam_p99, st.truth_seam_p95, ratio,
                st.seams, st.ms as u64
            ));
            keep.push((SoftParams { feather_px: soft.feather_px, sky_band: soft.sky_band }, pan, st.pct, st.err));
        }
        println!("  （{} 探针捕获 {:.0} ms）", name, pst.ms);

        // 图：只给"有缝"的地面镜做六联：真值 / 硬切 / 软 / 两张残差共用色阶 / 4× 缝特写
        if name.starts_with("地面") {
            let pan_hard = &keep[0].1;
            let pan_1px = &keep[1].1;
            let pan_soft = &keep[3].1;  // 羽化3px
            let mut mx = 1e-6f32;
            for i in 0..BW * BH {
                mx = mx.max(luma(pan_hard.truth[i])).max(luma(pan_hard.par[i]));
            }
            for (idx, src) in [
                (0usize, &pan_hard.truth),
                (1, &pan_hard.par),
                (2, &pan_1px.par),
                (3, &pan_soft.par),
            ] {
                let _ = idx;
                let mut q = vec![0u8; BW * BH * 3];
                for i in 0..BW * BH {
                    let v = match idx {
                        0 => luma(src[i]),
                        _ => luma(src[i]),
                    };
                    let g = ((v / mx).powf(0.6) * 255.0).clamp(0.0, 255.0) as u8;
                    q[i * 3] = g;
                    q[i * 3 + 1] = g;
                    q[i * 3 + 2] = g;
                }
                panels_all.push(q);
            }
            // 两张残差（硬切 vs 软），共用色阶
            let rmx = (0..BW * BH)
                .map(|i| (luma(pan_hard.par[i]) - luma(pan_hard.truth[i])).abs())
                .fold(1e-6f32, f32::max)
                .max(
                    (0..BW * BH)
                        .map(|i| (luma(pan_soft.par[i]) - luma(pan_soft.truth[i])).abs())
                        .fold(1e-6f32, f32::max),
                );
            for pan in [pan_hard, pan_1px] {
                let mut q = vec![0u8; BW * BH * 3];
                for i in 0..BW * BH {
                    let v = (luma(pan.par[i]) - luma(pan.truth[i])).abs();
                    let g = ((v / rmx).powf(0.6) * 255.0).clamp(0.0, 255.0) as u8;
                    q[i * 3] = g;
                    q[i * 3 + 1] = g;
                    q[i * 3 + 2] = g;
                }
                panels_all.push(q);
            }
            // 4× 特写：在"硬切残差最大"的位置取 40×30 窗口
            let mut best = (0usize, 0f32);
            for i in 0..BW * BH {
                let v = (luma(pan_hard.par[i]) - luma(pan_hard.truth[i])).abs();
                if v > best.1 {
                    best = (i, v);
                }
            }
            let cx = best.0 % BW;
            let cy = best.0 / BW;
            let x0 = cx.saturating_sub(20).min(BW - 40);
            let y0 = cy.saturating_sub(15).min(BH - 30);
            for pan in [pan_hard, pan_1px] {
                let mut q = vec![0u8; 160 * 120 * 3];
                for yy in 0..120 {
                    for xx in 0..160 {
                        let sx = x0 + xx / 4;
                        let sy = y0 + yy / 4;
                        let v = luma(pan.par[sy * BW + sx]);
                        let g = ((v / mx).powf(0.6) * 255.0).clamp(0.0, 255.0) as u8;
                        let i = (yy * 160 + xx) * 3;
                        q[i] = g;
                        q[i + 1] = g;
                        q[i + 2] = g;
                    }
                }
                panels_all.push(q);
            }
        }
    }

    let refs: Vec<&[u8]> = panels_all.iter().map(|p| p.as_slice()).collect();
    let (sw, sh_, strip) = hstack(BW, BH, &refs, 3, [18, 18, 18]);
    write_rgb(&out_dir.join("hybrid_soft_strip.png"), sw, sh_, &strip)?;

    let mut csv = lines.join("\n");
    csv.push('\n');
    std::fs::write(out_dir.join("hybrid_soft.csv"), csv)?;
    println!("\n产物：hybrid_soft_strip.png / hybrid_soft.csv");
    Ok(())
}

fn rough_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiImage, GiScene, GiMode};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::MirrorPanels;
    use depth_contract::rough::{compare, measure_rough, render_reflect};
    use depth_contract::scene::{base_camera, Scene};

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const TRUTH_K: usize = 32;

    println!("\n===== 第十九格：粗糙度（GGX 锥 vs 一条射线）=====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb {
            bmin: q.bmin,
            bmax: q.bmax,
        })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene {
        tris: vec![],
        splats: vec![],
        bg: sky,
    };
    let mut grid = P::Grid::build(
        &probe_scene,
        &tris,
        I::v3(-1.2, 0.3, -1.2),
        I::v3(1.2, 1.2, 1.2),
        [5, 3, 4],
        128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let shade = |q: V3, nq: V3, prim: usize, rng: &mut depth_contract::gi::Rng| -> V3 {
        let alb = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            alb.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            alb.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            alb.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| V3::new(0.0, 0.0, 0.0));

    // 地面镜：掠射面，粗糙度的伤害在这里最大
    let prim = 0usize;
    let rn = V3::new(0.0, 1.0, 0.0);
    let rc = 0.9f32;

    println!("  真值 = GGX 波瓣 {TRUTH_K} 样本；对照 = 单射线 / 锥 8 / 锥 16");
    println!(
        "  {:<6} {:<10} {:>8} {:>8} {:>8} {:>9}",
        "rough", "方法", "pct", "误差", "均值", "耗时ms"
    );

    let mut lines: Vec<String> = vec!["mirror,rough,method,pct,err,ms,truth_mean".to_string()];

    let mut img_srcs: Vec<(f32, Vec<Vec3>)> = Vec::new();
    for &r in &[0.10f32, 0.20, 0.35, 0.50] {
        let mut pan = MirrorPanels::new(BW, BH);
        let mut sh = shade;
        let approx = [(0.0f32, 1usize), (r, 8), (r, 16)];
        let (st, tms) = measure_rough(
            &cam, &s, &gi, prim, rn, rc, F0, r, TRUTH_K, &approx, 11, &mut sh, &mut pan,
        );
        println!(
            "  {:<6.2} 真值({} spp) {:.3}  —— {:.0} ms",
            r, TRUTH_K, st[0].truth_mean, tms
        );
        lines.push(format!(
            "floor,{:.2},truth{},{:.1},{:.1},{:.0},{:.3}",
            r, TRUTH_K, 100.0, 0.0, tms, st[0].truth_mean
        ));
        for (name, q) in [("单射线", &st[0]), ("锥8", &st[1]), ("锥16", &st[2])] {
            println!(
                "  {:<6} {:<10} {:>8.1} {:>8.1} {:>8.3} {:>9.0}",
                "", name, q.pct, q.err, q.mean, q.ms
            );
            lines.push(format!(
                "floor,{:.2},{},{:.1},{:.1},{:.0},{:.3}",
                r, name, q.pct, q.err, q.ms, q.truth_mean
            ));
        }
    }

    // ---- 图：两档粗糙度 × 四联（真值 / 单射线 / 锥8 / 锥16）----
    for &r in &[0.20f32, 0.50] {
        let mut sh = shade;
        let truth = render_reflect(&cam, &s, &gi, prim, rn, rc, F0, r, TRUTH_K, 11, &mut sh);
        let mut sh1 = shade;
        let mir = render_reflect(&cam, &s, &gi, prim, rn, rc, F0, 0.0, 1, 11, &mut sh1);
        let mut sh2 = shade;
        let c8 = render_reflect(&cam, &s, &gi, prim, rn, rc, F0, r, 8, 11, &mut sh2);
        let mut sh3 = shade;
        let c16 = render_reflect(&cam, &s, &gi, prim, rn, rc, F0, r, 16, 11, &mut sh3);
        let sm = compare(&truth, &mir);
        let s8 = compare(&truth, &c8);
        let s16 = compare(&truth, &c16);
        println!(
            "  图 {:.2}：单射线 {:.1}% / 锥8 {:.1}% / 锥16 {:.1}%",
            r, sm.err, s8.err, s16.err
        );
        img_srcs.push((r, truth.rgb.clone()));
        img_srcs.push((r, mir.rgb.clone()));
        img_srcs.push((r, c8.rgb.clone()));
        img_srcs.push((r, c16.rgb.clone()));
    }

    let mut mx = 1e-6f32;
    for (_, v) in &img_srcs {
        for i in 0..BW * BH {
            mx = mx.max(luma(v[i]));
        }
    }
    let mut panels: Vec<Vec<u8>> = Vec::new();
    for (_, v) in &img_srcs {
        let mut q = vec![0u8; BW * BH * 3];
        for i in 0..BW * BH {
            let g = ((luma(v[i]) / mx).powf(0.55) * 255.0).clamp(0.0, 255.0) as u8;
            q[i * 3] = g;
            q[i * 3 + 1] = g;
            q[i * 3 + 2] = g;
        }
        panels.push(q);
    }

    let (w1, h1, r1) = hstack(
        BW,
        BH,
        &[
            panels[0].as_slice(),
            panels[1].as_slice(),
            panels[2].as_slice(),
            panels[3].as_slice(),
        ],
        3,
        [18, 18, 18],
    );
    let (w2, h2, r2) = hstack(
        BW,
        BH,
        &[
            panels[4].as_slice(),
            panels[5].as_slice(),
            panels[6].as_slice(),
            panels[7].as_slice(),
        ],
        3,
        [18, 18, 18],
    );
    let _ = (w2, h2);
    let (sw, sh, fin) = vstack(w1, &[r1.as_slice(), r2.as_slice()], h1, 6, [18, 18, 18]);
    write_rgb(&out_dir.join("rough_strip.png"), sw, sh, &fin)?;

    let mut csv = lines.join("\n");
    csv.push('\n');
    std::fs::write(out_dir.join("rough.csv"), csv)?;
    println!("\n产物：rough_strip.png / rough.csv");
    Ok(())
}

fn alb_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_fb, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const TK: usize = 32;

    println!("===== 第二十六格：albedo 对比强度扫描（暗半从 0.52 压到 0.05）=====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);

    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pc = V3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let pn = V3::new(0.0, 1.0, 0.0);

    println!(
        "  {:<6} {:<8} {:>7} {:>7} {:>8} {:>8} {:>6} {:>7} {:>7}",
        "暗albedo", "兜底", "pct", "误差", "右半误差", "右半pct", "缝比值", "左半误差", "耗时ms"
    );

    let mut lines: Vec<String> = vec![
        "alb,mech,pct,err,err_dark,pct_dark,ratio,err_light,ms".to_string(),
    ];
    let mut imgs: Vec<(String, Vec<V3>, Vec<V3>)> = Vec::new();

    for &alb_dark in &[0.52f32, 0.40, 0.30, 0.22, 0.14, 0.08, 0.05] {
        // 整块地面 rough 0.40：只把"谁准"交给 albedo 对比来判
        let mut map = vec![0.40f32; BW * BH];
        for i in 0..BW * BH {
            map[i] = 0.40;
        }
        let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
            let sg = sg_of(q);
            let alb = if prim == 0 && sg > 0.0 {
                V3::new(alb_dark, alb_dark, alb_dark + 0.01)
            } else {
                s.prims[prim].albedo
            };
            let e = s.sun_irradiance(q, nq, 1, rng);
            let ee = env(q, nq);
            let ei = s.gather(q, nq);
            V3::new(
                alb.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
                alb.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
                alb.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
            )
        };

        let mut sh0 = shade;
        let (cube, _p) = capture_gi(&s, pc, 48, &mut sh0);
        let mut shp = shade;
        let (pv, _pms, _sk) = planar_view_flip(&cam, &s, V3::new(0.0, 0.0, 0.0), pn, &mut shp, 2);
        let prm = SsrParams::default();

        for (mech, fb) in [("探针", "探针"), ("平面", "平面")] {
            let mut m = MixParams::default();
            m.rough = 0.40;
            m.cone = 8;
            m.feather_px = 1.0;
            m.truth_cone = TK;
            m.sky_if_up = true;
            m.planar_w = if fb == "平面" { 1.0 } else { 0.0 };
            if fb == "平面" {
                m.fb = depth_contract::hybrid::Fb::Planar;
            }
            let mut pan = MirrorPanels::new(BW, BH);
            let mut sh = shade;
            let st = measure_rough_mix_fb(
                &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
                Some(&pv), Some(&map), &mut pan,
            );

            // 左半 / 右半分开的误差
            let (mut nl, mut dl, mut nd, mut dd) = (0.0f64, 1e-12f64, 0.0f64, 1e-12f64);
            for i in 0..BW * BH {
                if gi.prim[i] != 0 || pan.truth[i].x.abs() < 0.0 {
                    // prim 过滤即可
                }
                if gi.prim[i] != 0 {
                    continue;
                }
                let a = luma(pan.par[i]) as f64;
                let b = luma(pan.truth[i]) as f64;
                if sg_of(gi.pos[i]) < 0.0 {
                    nl += (a - b).abs();
                    dl += b;
                } else {
                    nd += (a - b).abs();
                    dd += b;
                }
            }
            let err_light = (nl / dl * 100.0) as f32;
            let err_dark = (nd / dd * 100.0) as f32;
            let pct_dark = (dd / 1e-9) as f32;
            let _ = pct_dark;

            // 右半（暗部）的能量比：用 truth 同一半的和当分母
            let mut sum_p = 0.0f64;
            let mut sum_t = 1e-12f64;
            for i in 0..BW * BH {
                if gi.prim[i] != 0 || sg_of(gi.pos[i]) < 0.0 {
                    continue;
                }
                sum_p += luma(pan.par[i]) as f64;
                sum_t += luma(pan.truth[i]) as f64;
            }
            let dark_pct = (sum_p / sum_t * 100.0) as f32;
            let ratio = st.seam_p95 / st.truth_seam_p95.max(1e-9);

            println!(
                "  {:<6.2} {:<8} {:>7.1} {:>7.1} {:>8.1} {:>8.1} {:>6.2}× {:>7.1} {:>7.0}",
                alb_dark, mech, st.pct, st.err, err_dark, dark_pct, ratio, err_light, st.ms
            );
            lines.push(format!(
                "{:.2},{},{:.1},{:.1},{:.1},{:.1},{:.2},{:.1},{}",
                alb_dark, mech, st.pct, st.err, err_dark, dark_pct, ratio, err_light,
                st.ms as u64
            ));
            if (alb_dark - 0.52).abs() < 1e-6 || (alb_dark - 0.05).abs() < 1e-6 {
                imgs.push((format!("a{:.2} {mech}", alb_dark), pan.truth.clone(), pan.par.clone()));
            }
        }
    }

    let mut mx = 1e-6f32;
    for (_, t, _) in &imgs {
        for i in 0..BW * BH {
            mx = mx.max(luma(t[i]));
        }
    }
    let rows = imgs.len();
    let mut buf = vec![0u8; BW * rows * BH * 3 * 2];
    for (ri, (_, t, h)) in imgs.iter().enumerate() {
        for (ci, src) in [t, h].iter().enumerate() {
            for y in 0..BH {
                for x in 0..BW {
                    let c = src[y * BW + x];
                    let px = ((ri * BH + y) * BW * 2 + ci * BW + x) * 3;
                    let v = |f: f32| -> u8 {
                        let q = (f / mx).min(1.0).powf(1.0 / 2.2);
                        (q * 255.0).round() as u8
                    };
                    buf[px] = v(c.x);
                    buf[px + 1] = v(c.y);
                    buf[px + 2] = v(c.z);
                }
            }
        }
    }
    write_rgb(&out_dir.join("alb_strip.png"), BW * 2, BH * rows, &buf)?;
    std::fs::write(out_dir.join("alb.csv"), lines.join("\n") + "\n")?;
    println!("产物：alb_strip.png / alb.csv");
    Ok(())
}

fn matb2_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_fb, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const TK: usize = 32;

    println!("===== 第二十五格：斜边 + albedo 双变的材质边界（30°）=====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene {
        tris: vec![],
        splats: vec![],
        bg: sky,
    };
    let mut grid = P::Grid::build(
        &probe_scene,
        &tris,
        I::v3(-1.2, 0.3, -1.2),
        I::v3(1.2, 1.2, 1.2),
        [5, 3, 4],
        128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);

    // 斜 30° 的分界线：sg = x·cos30 + z·sin30，sg < 0 → 漆面（rough .10 / albedo .52,.44,.34）
    //                                              sg > 0 → 塑料（rough .40 / albedo .18,.18,.19）
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };
    let rough_of = |sg: f32, band: f32| -> f32 {
        if band <= 1e-6 {
            if sg < 0.0 { 0.10 } else { 0.40 }
        } else {
            let t = ((sg + band) / (2.0 * band)).clamp(0.0, 1.0);
            let sm = t * t * (3.0 - 2.0 * t);
            0.10 + 0.30 * sm
        }
    };

    let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
        let sg = sg_of(q);
        let alb = if prim == 0 && sg > 0.0 {
            V3::new(0.18, 0.18, 0.19)
        } else {
            s.prims[prim].albedo
        };
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            alb.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            alb.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            alb.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pc = V3::new(0.0, 1.20, 0.0);
    let mut sh0 = shade;
    let (cube, _p) = capture_gi(&s, pc, 48, &mut sh0);
    let mut shp = shade;
    let (pv, pms, _sk) = planar_view_flip(
        &cam, &s,
        V3::new(0.0, 0.0, 0.0),
        V3::new(0.0, 1.0, 0.0),
        &mut shp, 2,
    );
    println!("  （镜像视图 {:.0} ms）", pms);

    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let prim = 0usize;
    let rn = V3::new(0.0, 1.0, 0.0);
    let rc = 0.9f32;
    let prm = SsrParams::default();

    println!(
        "  {:<16} {:>7} {:>7} {:>8} {:>8} {:>7} {:>8} {:>8}",
        "变体", "pct", "误差", "接缝p95", "比值", "跨界对", "边界阶跃", "真值阶跃"
    );

    let mut lines: Vec<String> = vec![
        "variant,band_m,pct,err,seam_p95,truth_seam_p95,ratio,pairs,mat_step,truth_step,ms"
            .to_string(),
    ];
    let mut imgs: Vec<(String, Vec<V3>, Vec<V3>)> = Vec::new();

    // (名字, band_m, 兜底, 自动权重)
    let arms: [(&str, f32, &str, bool); 5] = [
        ("斜硬切 探针", 0.0, "探针", false),
        ("斜硬切 平面", 0.0, "平面", false),
        ("斜硬切 auto_w", 0.0, "混合", true),
        ("斜带.10m auto_w", 0.10, "混合", true),
        ("斜带.25m auto_w", 0.25, "混合", true),
    ];

    for (name, band, fb, auto) in arms {
        let mut map = vec![0.0f32; BW * BH];
        for i in 0..BW * BH {
            map[i] = rough_of(sg_of(gi.pos[i]), band);
        }
        let mut m = MixParams::default();
        m.rough = 0.10;
        m.cone = 8;
        m.feather_px = 1.0;
        m.truth_cone = TK;
        m.sky_if_up = true;
        m.auto_w = auto;
        m.planar_w = if fb == "平面" { 1.0 } else { 0.0 };
        if fb == "平面" {
            m.fb = depth_contract::hybrid::Fb::Planar;
        }
        let mut pan = MirrorPanels::new(BW, BH);
        let mut sh = shade;
        let st = measure_rough_mix_fb(
            &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, prim, rn, rc, F0, &prm, &m,
            Some(&pv), Some(&map), &mut pan,
        );

        // 跨界相邻像素对（右邻 + 下邻），只取地面
        let mut sp: Vec<f32> = Vec::new();
        let mut stp: Vec<f32> = Vec::new();
        let mut pairs = 0usize;
        for y in 0..BH {
            for x in 0..BW {
                let i = y * BW + x;
                if gi.prim[i] != prim {
                    continue;
                }
                for j in [i + 1, i + BW] {
                    if j >= BW * BH || gi.prim[j] != prim {
                        continue;
                    }
                    let a = sg_of(gi.pos[i]);
                    let b = sg_of(gi.pos[j]);
                    if (a < 0.0) == (b < 0.0) {
                        continue;
                    }
                    sp.push((luma(pan.par[i]) - luma(pan.par[j])).abs());
                    stp.push((luma(pan.truth[i]) - luma(pan.truth[j])).abs());
                    pairs += 1;
                }
            }
        }
        let p95 = |v: &mut Vec<f32>| -> f32 {
            if v.is_empty() {
                return 0.0;
            }
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            v[((v.len() as f32 * 0.95) as usize).min(v.len() - 1)]
        };
        let (sp95, st95) = (p95(&mut sp), p95(&mut stp));
        let ratio = st.seam_p95 / st.truth_seam_p95.max(1e-9);

        println!(
            "  {:<16} {:>7.1} {:>7.1} {:>8.4} {:>6.2}× {:>8} {:>8.4} {:>8.4}",
            name, st.pct, st.err, st.seam_p95, ratio, pairs, sp95, st95
        );
        lines.push(format!(
            "{},{:.2},{:.1},{:.1},{:.4},{:.4},{:.2},{},{:.4},{:.4},{}",
            name, band, st.pct, st.err, st.seam_p95, st.truth_seam_p95, ratio, pairs, sp95, st95,
            st.ms as u64
        ));
        imgs.push((name.to_string(), pan.truth.clone(), pan.par.clone()));
    }

    let mut mx = 1e-6f32;
    for (_, t, _) in &imgs {
        for i in 0..BW * BH {
            mx = mx.max(luma(t[i]));
        }
    }
    let rows = imgs.len();
    let mut buf = vec![0u8; BW * rows * BH * 3 * 2];
    for (ri, (_, t, h)) in imgs.iter().enumerate() {
        for (ci, src) in [t, h].iter().enumerate() {
            for y in 0..BH {
                for x in 0..BW {
                    let c = src[y * BW + x];
                    let px = ((ri * BH + y) * BW * 2 + ci * BW + x) * 3;
                    let v = |f: f32| -> u8 {
                        let q = (f / mx).min(1.0).powf(1.0 / 2.2);
                        (q * 255.0).round() as u8
                    };
                    buf[px] = v(c.x);
                    buf[px + 1] = v(c.y);
                    buf[px + 2] = v(c.z);
                }
            }
        }
    }
    write_rgb(&out_dir.join("matb2_strip.png"), BW * 2, BH * rows, &buf)?;
    std::fs::write(out_dir.join("matb2.csv"), lines.join("\n") + "\n")?;
    println!("产物：matb2_strip.png / matb2.csv");
    Ok(())
}

fn matb_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix, measure_rough_mix_fb, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const TK: usize = 32;

    println!("===== 第二十四格：材质边界（左清漆 0.10 / 右底漆 0.40）=====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb {
            bmin: q.bmin,
            bmax: q.bmax,
        })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene {
        tris: vec![],
        splats: vec![],
        bg: sky,
    };
    let mut grid = P::Grid::build(
        &probe_scene,
        &tris,
        I::v3(-1.2, 0.3, -1.2),
        I::v3(1.2, 1.2, 1.2),
        [5, 3, 4],
        128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
        let alb = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            alb.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            alb.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            alb.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pc = V3::new(0.0, 1.20, 0.0);
    let mut sh0 = shade;
    let (cube, _p) = capture_gi(&s, pc, 48, &mut sh0);
    let mut shp = shade;
    let (pv, pms, _sk) = planar_view_flip(
        &cam, &s,
        V3::new(0.0, 0.0, 0.0),
        V3::new(0.0, 1.0, 0.0),
        &mut shp, 2,
    );
    println!("  （镜像视图 {:.0} ms）", pms);

    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let prim = 0usize;
    let rn = V3::new(0.0, 1.0, 0.0);
    let rc = 0.9f32;
    let prm = SsrParams::default();

    // 逐像素 rough：左半 0.10、右半 0.40，band 像素内线性过渡
    let mid = BW / 2;
    let mkmap = |band: usize| -> Vec<f32> {
        let mut m = vec![0.0f32; BW * BH];
        for y in 0..BH {
            for x in 0..BW {
                let t = if band == 0 {
                    if x < mid { 0.0 } else { 1.0 }
                } else {
                    let half = band as f32 * 0.5;
                    (((x as f32 + 0.5 - mid as f32) + half) / band as f32).clamp(0.0, 1.0)
                };
                let sm = t * t * (3.0 - 2.0 * t);
                m[y * BW + x] = 0.10 + 0.30 * sm;
            }
        }
        m
    };

    println!(
        "  {:<14} {:>7} {:>7} {:>7} {:>8} {:>8} {:>8} {:>7}",
        "变体", "pct", "误差", "带内误差", "接缝p95", "比值", "材质阶跃", "真值阶跃"
    );

    let mut lines: Vec<String> = vec![
        "variant,band,pct,err,band_err,seam_p95,truth_seam_p95,ratio,mat_step,truth_step,ms"
            .to_string(),
    ];
    let mut imgs: Vec<(String, Vec<V3>, Vec<V3>)> = Vec::new();

    // (名字, band, 兜底, 自动权重)
    let arms: [(&str, usize, &str, bool); 6] = [
        ("硬切 探针", 0, "探针", false),
        ("硬切 平面", 0, "平面", false),
        ("硬切 auto_w", 0, "混合", true),
        ("带16 auto_w", 16, "混合", true),
        ("带32 auto_w", 32, "混合", true),
        ("带32 探针", 32, "探针", false),
    ];

    for (name, band, fb, auto) in arms {
        let map = mkmap(band);
        let mut m = MixParams::default();
        m.rough = 0.10;
        m.cone = 8;
        m.feather_px = 1.0;
        m.truth_cone = TK;
        m.sky_if_up = true;
        m.auto_w = auto;
        m.planar_w = if fb == "平面" { 1.0 } else { 0.0 };
        if fb == "平面" {
            m.fb = depth_contract::hybrid::Fb::Planar;
        }
        let mut pan = MirrorPanels::new(BW, BH);
        let mut sh = shade;
        let st = measure_rough_mix_fb(
            &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, prim, rn, rc, F0, &prm, &m,
            Some(&pv), Some(&map), &mut pan,
        );

        // 材质边界处的阶跃（跨界相邻像素对的 |ΔL| p95）与带内误差
        let mut step_p: Vec<f32> = Vec::new();
        let mut step_t: Vec<f32> = Vec::new();
        for y in 0..BH {
            let a = y * BW + mid - 1;
            let b = y * BW + mid;
            if gi.prim[a] == prim && gi.prim[b] == prim {
                step_p.push((luma(pan.par[a]) - luma(pan.par[b])).abs());
                step_t.push((luma(pan.truth[a]) - luma(pan.truth[b])).abs());
            }
        }
        let p95 = |v: &mut Vec<f32>| -> f32 {
            if v.is_empty() {
                return 0.0;
            }
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            v[((v.len() as f32 * 0.95) as usize).min(v.len() - 1)]
        };
        let (sp, stp) = (p95(&mut step_p), p95(&mut step_t));

        let mut num = 0.0f64;
        let mut den = 0.0f64;
        let mut cnt = 0usize;
        for y in 0..BH {
            for x in mid.saturating_sub(16)..(mid + 16).min(BW) {
                let i = y * BW + x;
                if gi.prim[i] != prim {
                    continue;
                }
                let a = luma(pan.par[i]) as f64;
                let b = luma(pan.truth[i]) as f64;
                num += (a - b).abs();
                den += b;
                cnt += 1;
            }
        }
        let band_err = if den > 1e-9 { num / den * 100.0 } else { 0.0 };
        let ratio = st.seam_p95 / st.truth_seam_p95.max(1e-9);

        println!(
            "  {:<14} {:>7.1} {:>7.1} {:>8.1} {:>8.4} {:>6.2}× {:>8.4} {:>8.4}",
            name, st.pct, st.err, band_err, st.seam_p95, ratio, sp, stp
        );
        lines.push(format!(
            "{},{},{:.1},{:.1},{:.1},{:.4},{:.4},{:.2},{:.4},{:.4},{}",
            name, band, st.pct, st.err, band_err, st.seam_p95, st.truth_seam_p95, ratio, sp, stp,
            st.ms as u64
        ));
        if cnt > 0 {}
        imgs.push((name.to_string(), pan.truth.clone(), pan.par.clone()));
    }

    // ---- 图：每格左真值右近似，纵向排列 ----
    let mut mx = 1e-6f32;
    for (_, t, _) in &imgs {
        for i in 0..BW * BH {
            mx = mx.max(luma(t[i]));
        }
    }
    let rows = imgs.len();
    let mut buf = vec![0u8; BW * rows * BH * 3 * 2];
    for (ri, (_, t, h)) in imgs.iter().enumerate() {
        for (ci, src) in [t, h].iter().enumerate() {
            for y in 0..BH {
                for x in 0..BW {
                    let c = src[y * BW + x];
                    let px = ((ri * BH + y) * BW * 2 + ci * BW + x) * 3;
                    let v = |f: f32| -> u8 {
                        let q = (f / mx).min(1.0).powf(1.0 / 2.2);
                        (q * 255.0).round() as u8
                    };
                    buf[px] = v(c.x);
                    buf[px + 1] = v(c.y);
                    buf[px + 2] = v(c.z);
                }
            }
        }
    }
    write_rgb(&out_dir.join("matb_strip.png"), BW * 2, BH * rows, &buf)?;
    std::fs::write(out_dir.join("matb.csv"), lines.join("\n") + "\n")?;
    println!("产物：matb_strip.png / matb.csv");
    Ok(())
}

fn rbal_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_fb, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;
    use std::time::Instant;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const TK: usize = 32;

    println!("===== 第二十三格：按粗糙度分权重（探针 vs 平面接管）=====");
    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene {
        tris: vec![],
        splats: vec![],
        bg: sky,
    };
    let mut grid = P::Grid::build(
        &probe_scene,
        &tris,
        I::v3(-1.2, 0.3, -1.2),
        I::v3(1.2, 1.2, 1.2),
        [5, 3, 4],
        96,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    let env = Box::new(move |p: V3, n: V3| grid.at(p, n));
    s.build_bounce_env(1, 4, &*env);
    let shade = |p: V3, n: V3, prim: usize, rng: &mut Rng| -> V3 {
        let alb = s.prims[prim].albedo;
        let e = s.sun_irradiance(p, n, 1, rng);
        let q = p + n * 0.02;
        let ee = env(q, n);
        let ei = s.gather(q, n);
        V3::new(
            alb.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            alb.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            alb.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pc = V3::new(0.0, 1.20, 0.0);
    let mut sh0 = shade;
    let (cube, _p) = capture_gi(&s, pc, 48, &mut sh0);
    let mut shp = shade;
    let (pv, pms, _sk) = depth_contract::reflprobe::planar_view_flip(
        &cam, &s, V3::new(0.0, 0.0, 0.0), V3::new(0.0, 1.0, 0.0), &mut shp, 2,
    );
    println!("  （镜像视图 {:.0} ms）", pms);

    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let prim = 0usize;
    let rn = V3::new(0.0, 1.0, 0.0);
    let rc = 0.9f32;
    let prm = SsrParams::default();

    println!(
        "  {:<4} {:<6} {:>7} {:>7} {:>8} {:>8} {:>7} {:>7}",
        "组", "rough", "pct", "误差", "接缝p95", "真值p95", "比值", "耗时ms"
    );

    let mut lines: Vec<String> =
        vec!["group,rough,mech,w,pct,err,seam_p95,truth_seam_p95,ratio,ms".to_string()];
    let mut imgs: Vec<(String, Vec<V3>, Vec<V3>)> = Vec::new();

    // A 组：两种兜底在每个粗糙度上的表现（w 取端点）
    for &r in &[0.02f32, 0.05, 0.10, 0.15, 0.20, 0.30, 0.40] {
        for (mn, w) in [("探针", 0.0f32), ("平面", 1.0)] {
            let mut m = MixParams::default();
            m.rough = r;
            m.cone = 8;
            m.feather_px = 1.0;
            m.truth_cone = TK;
            m.sky_if_up = mn == "探针";
            m.planar_w = w;
            let mut pan = MirrorPanels::new(BW, BH);
            let mut sh = shade;
            let st = depth_contract::hybrid::measure_rough_mix_fb(
                &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, prim, rn, rc, F0, &prm, &m,
                Some(&pv), None, &mut pan,
            );
            let ratio = st.seam_p95 / st.truth_seam_p95.max(1e-9);
            println!(
                "  A    {:<6.2} {:>7.1} {:>7.1} {:>8.4} {:>8.4} {:>6.2}× {:>7.0}",
                r, st.pct, st.err, st.seam_p95, st.truth_seam_p95, ratio, st.ms
            );
            lines.push(format!(
                "A,{:.2},{},{:.0},{:.1},{:.1},{:.4},{:.4},{:.2},{}",
                r, mn, w, st.pct, st.err, st.seam_p95, st.truth_seam_p95, ratio, st.ms as u64
            ));
            if (r - 0.40).abs() < 1e-6 || (r - 0.15).abs() < 1e-6 {
                imgs.push((format!("r{:.2} {mn}", r), pan.truth.clone(), pan.par.clone()));
            }
        }
    }

    // B 组：高粗糙度掺一部分平面视图（探针那一路保留判天）
    for &r in &[0.15f32, 0.40] {
        for w in [0.0f32, 0.25, 0.5, 0.75] {
            let mut m = MixParams::default();
            m.rough = r;
            m.cone = 8;
            m.feather_px = 1.0;
            m.truth_cone = TK;
            m.sky_if_up = true;
            m.planar_w = w;
            let mut pan = MirrorPanels::new(BW, BH);
            let mut sh = shade;
            let st = depth_contract::hybrid::measure_rough_mix_fb(
                &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, prim, rn, rc, F0, &prm, &m,
                Some(&pv), None, &mut pan,
            );
            let ratio = st.seam_p95 / st.truth_seam_p95.max(1e-9);
            println!(
                "  B    {:<6.2} {:>7.1} {:>7.1} {:>8.4} {:>8.4} {:>6.2}× {:>7.0}  w={:.2}",
                r, st.pct, st.err, st.seam_p95, st.truth_seam_p95, ratio, st.ms, w
            );
            lines.push(format!(
                "B,{:.2},混合,{:.2},{:.1},{:.1},{:.4},{:.4},{:.2},{}",
                r, w, st.pct, st.err, st.seam_p95, st.truth_seam_p95, ratio, st.ms as u64
            ));
            if (r - 0.40).abs() < 1e-6 && (w - 0.50).abs() < 1e-6 {
                imgs.push((format!("r0.40 w50"), pan.truth.clone(), pan.par.clone()));
            }
        }
    }

    // ---- 图：每格左真值右近似，纵向排列 ----
    let mut mx = 1e-6f32;
    for (_, t, _) in &imgs {
        for i in 0..BW * BH {
            mx = mx.max(luma(t[i]));
        }
    }
    let rows = imgs.len();
    let mut buf = vec![0u8; BW * rows * BH * 3 * 2];
    for (ri, (_, t, h)) in imgs.iter().enumerate() {
        for (ci, src) in [t, h].iter().enumerate() {
            for y in 0..BH {
                for x in 0..BW {
                    let c = src[y * BW + x];
                    let px = ((ri * BH + y) * BW * 2 + ci * BW + x) * 3;
                    let v = |f: f32| -> u8 {
                        let q = (f / mx).min(1.0).powf(1.0 / 2.2);
                        (q * 255.0).round() as u8
                    };
                    buf[px] = v(c.x);
                    buf[px + 1] = v(c.y);
                    buf[px + 2] = v(c.z);
                }
            }
        }
    }
    write_rgb(&out_dir.join("rbal_strip.png"), BW * 2, BH * rows, &buf)?;
    std::fs::write(out_dir.join("rbal.csv"), lines.join("\n") + "\n")?;
    println!("产物：rbal_strip.png / rbal.csv");
    Ok(())
}

fn roughmix_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiImage, GiScene, GiMode};
    use depth_contract::hybrid::{measure_rough_mix, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const TK: usize = 32;

    println!("\n===== 第二十二格：把偏差距降下来（探针分辨率 vs 平面接管）=====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb {
            bmin: q.bmin,
            bmax: q.bmax,
        })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene {
        tris: vec![],
        splats: vec![],
        bg: sky,
    };
    let mut grid = P::Grid::build(
        &probe_scene,
        &tris,
        I::v3(-1.2, 0.3, -1.2),
        I::v3(1.2, 1.2, 1.2),
        [5, 3, 4],
        128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let shade = |q: V3, nq: V3, prim: usize, rng: &mut depth_contract::gi::Rng| -> V3 {
        let alb = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            alb.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            alb.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            alb.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pc = V3::new(0.0, 1.20, 0.0);
    let mut sh0 = shade;
    let (cube, pst) = capture_gi(&s, pc, 48, &mut sh0);
    let mut sh0b = shade;
    let (cube96, pst96) = capture_gi(&s, pc, 96, &mut sh0b);
    println!("  （探针 48² {:.0} ms / 96² {:.0} ms）", pst.ms, pst96.ms);
    let mut shp = shade;
    let (planar_view, pms, psk) = depth_contract::reflprobe::planar_view_flip(
        &cam, &s, V3::new(0.0, 0.0, 0.0), V3::new(0.0, 1.0, 0.0), &mut shp, 1,
    );
    let mut shp2 = shade;
    let (planar_id, _, _) = depth_contract::reflprobe::planar_view_flip(
        &cam, &s, V3::new(0.0, 0.0, 0.0), V3::new(0.0, 1.0, 0.0), &mut shp2, 0,
    );
    let mut shp3 = shade;
    let (planar_v, _, _) = depth_contract::reflprobe::planar_view_flip(
        &cam, &s, V3::new(0.0, 0.0, 0.0), V3::new(0.0, 1.0, 0.0), &mut shp3, 2,
    );
    println!("  （地面镜像视图 {:.0} ms，斜裁剪跳过 {} 次）", pms, psk);

    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let prim = 0usize;
    let rn = V3::new(0.0, 1.0, 0.0);
    let rc = 0.9f32;
    let prm = SsrParams::default();

    println!(
        "  {:<5} {:<14} {:>7} {:>7} {:>8} {:>8} {:>7} {:>5} {:>7}",
        "rough", "变体", "pct", "误差", "接缝p95", "真值p95", "比值", "σ", "耗时ms"
    );

    let mk = |cone: usize, feather: f32, gain: f32, fb: &str| MixParams {
        rough: 0.0,
        cone,
        feather_px: feather,
        truth_cone: TK,
        sky_if_up: fb == "探针",
        binary_mask: false,
        sigma_gain: gain,
        sigma_max: 5.0,
        planar_w: 0.0,
        auto_w: false,
        alb_w: false,
        joint_w: false,
        reshade: false,
        full_shade: false,
        no_parallax: false,
        graze_mix: 0.0,
        graze_env: false,
        fb_n: 0,
        fb_switch: 0.15,
        fb_strat: false,
        seed: 0x20a7,
        fb_tries: 8,
        fb_fail_probe: false,
        truth_fix: false,
        fb_fix: false,
        full_sun: 8,
        full_px_center: false,
        full_oracle: 0,
        same_stream: false,
        strat_mode: 0,
        feather_mode: 0,
        fb: if fb == "探针" {
            depth_contract::hybrid::Fb::Probe
        } else {
            depth_contract::hybrid::Fb::Planar
        },
    };
    // (名字, 锥数, 羽化, σ 增益, 兜底, 用 96² 探针?)
    let variants: [(&str, usize, f32, f32, &str, bool); 13] = [
        ("常数1px", 8, 1.0, 0.0, "探针", false),
        ("常数8px", 8, 8.0, 0.0, "探针", false),
        ("自适应x1", 8, 1.0, 1.0, "探针", false),
        ("探针48", 8, 1.0, 0.0, "探针", false),
        ("探针96", 8, 1.0, 0.0, "探针", true),
        ("平面接管", 8, 1.0, 0.0, "平面", false),
        ("平面接管锥4", 4, 1.0, 0.0, "平面", false),
        ("平面接管无羽化", 8, 0.0, 0.0, "平面", false),
        ("平面接管锥4无羽", 4, 0.0, 0.0, "平面", false),
        ("平面恒等索引", 8, 1.0, 0.0, "平面恒等", false),
        ("平面恒等锥4", 4, 1.0, 0.0, "平面恒等", false),
        ("平面垂直翻", 8, 1.0, 0.0, "平面垂直", false),
        ("平面垂直锥4", 4, 1.0, 0.0, "平面垂直", false),
    ];

    let mut lines: Vec<String> =
        vec!["mirror,rough,variant,pct,err,seam_p95,truth_seam_p95,ratio,seams,sigma,ms".to_string()];
    let mut imgs: Vec<(f32, Vec<V3>, Vec<V3>)> = Vec::new();

    for &r in &[0.20f32, 0.40] {
        for (name, cone, feather, gain, fb, use96) in variants {
            let mut v = mk(cone, feather, gain, fb);
            v.rough = r;
            let mut pan = MirrorPanels::new(BW, BH);
            let mut sh = shade;
            let c = if use96 { &cube96 } else { &cube };
            let pv = if fb.starts_with("平面恒等") {
                &planar_id
            } else if fb.starts_with("平面垂直") {
                &planar_v
            } else {
                &planar_view
            };
            let st = if fb != "探针" {
                depth_contract::hybrid::measure_rough_mix_fb(
                    &cam, &s, &gi, c, pc, bmin, bmax, &mut sh, prim, rn, rc, F0, &prm, &v,
                    Some(pv), None, &mut pan,
                )
            } else {
                measure_rough_mix(
                    &cam, &s, &gi, c, pc, bmin, bmax, &mut sh, prim, rn, rc, F0, &prm, &v,
                    &mut pan,
                )
            };
            let ratio = if st.truth_seam_p95 > 1e-9 {
                st.seam_p95 / st.truth_seam_p95
            } else {
                0.0
            };
            println!(
                "  {:<5.2} {:<14} {:>7.1} {:>7.1} {:>8.4} {:>8.4} {:>6.2}× {:>5.2} {:>7.0}",
                r, name, st.pct, st.err, st.seam_p95, st.truth_seam_p95, ratio, st.sigma_mean, st.ms
            );
            lines.push(format!(
                "floor,{:.2},{},{:.1},{:.1},{:.4},{:.4},{:.2},{},{:.2},{}",
                r,
                name,
                st.pct,
                st.err,
                st.seam_p95,
                st.truth_seam_p95,
                ratio,
                st.seams,
                st.sigma_mean,
                st.ms as u64
            ));
            if name == "探针48" || name == "平面垂直翻" {
                imgs.push((r, pan.truth.clone(), pan.par.clone()));
            }
        }
    }

    // ---- 图：两档 × 二联（真值 / 锥8+1px）----
    let mut mx = 1e-6f32;
    for (_, t, _) in &imgs {
        for i in 0..BW * BH {
            mx = mx.max(luma(t[i]));
        }
    }
    let mut rows: Vec<Vec<u8>> = Vec::new();
    for (_, t, h) in &imgs {
        for src in [t, h] {
            let mut q = vec![0u8; BW * BH * 3];
            for i in 0..BW * BH {
                let g = ((luma(src[i]) / mx).powf(0.55) * 255.0).clamp(0.0, 255.0) as u8;
                q[i * 3] = g;
                q[i * 3 + 1] = g;
                q[i * 3 + 2] = g;
            }
            rows.push(q);
        }
    }
    // rows = [.20 truth(mir), .20 hyb(mir), .20 truth(cone), .20 hyb(cone), .40 ...]
    let (w1, h1, r1) = hstack(
        BW,
        BH,
        &[rows[0].as_slice(), rows[3].as_slice()],
        3,
        [18, 18, 18],
    );
    let (w2, h2, r2) = hstack(
        BW,
        BH,
        &[rows[4].as_slice(), rows[7].as_slice()],
        3,
        [18, 18, 18],
    );
    let _ = (w2, h2);
    let (sw, sh, fin) = vstack(w1, &[r1.as_slice(), r2.as_slice()], h1, 6, [18, 18, 18]);
    write_rgb(&out_dir.join("roughmix_strip.png"), sw, sh, &fin)?;

    let mut csv = lines.join("\n");
    csv.push('\n');
    std::fs::write(out_dir.join("roughmix.csv"), csv)?;
    println!("\n产物：roughmix_strip.png / roughmix.csv");
    Ok(())
}

fn pw_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_alb, measure_rough_mix_fb, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const TK: usize = 16;

    println!("===== 第二十七格：逐像素 albedo 权重接管（整块不再一刀切）=====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);

    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pc = V3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let pn = V3::new(0.0, 1.0, 0.0);
    let prm = SsrParams::default();

    println!(
        "  {:<6} {:<10} {:>7} {:>7} {:>9} {:>8} {:>7} {:>7} {:>7}",
        "暗albedo", "机制", "pct", "误差", "暗半误差", "亮半误差", "缝比值", "界残差", "耗时ms"
    );
    let mut lines = vec!["alb,mech,pct,err,err_dark,err_light,ratio,boundary,w_mean,ms".to_string()];
    let mut imgs: Vec<(String, Vec<V3>, Vec<V3>)> = Vec::new();

    for &alb_dark in &[0.52f32, 0.22, 0.05] {
        let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
            let sg = sg_of(q);
            let alb = if prim == 0 && sg > 0.0 {
                V3::new(alb_dark, alb_dark, alb_dark + 0.01)
            } else {
                s.prims[prim].albedo
            };
            let e = s.sun_irradiance(q, nq, 1, rng);
            let ee = env(q, nq);
            let ei = s.gather(q, nq);
            V3::new(
                alb.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
                alb.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
                alb.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
            )
        };
        let mut sh0 = shade;
        let (cube, _p) = capture_gi(&s, pc, 48, &mut sh0);
        let mut shp = shade;
        let (pv, _pms, _sk) = planar_view_flip(&cam, &s, V3::new(0.0, 0.0, 0.0), pn, &mut shp, 2);

        // G-buffer 的 albedo 通道：暗半 albi_dark，其余是地面 albedo 的亮度
        let mut alb_map = vec![0.0f32; BW * BH];
        for i in 0..BW * BH {
            alb_map[i] = if sg_of(gi.pos[i]) > 0.0 {
                alb_dark
            } else {
                luma(s.prims[0].albedo)
            };
        }
        let map = vec![0.40f32; BW * BH];

        for (mech, fb, w, aw) in [
            ("探针", "探针", 0.0f32, false),
            ("平面", "平面", 1.0f32, false),
            ("逐像素a", "探针", 0.0, true),
            ("定值w0.5", "探针", 0.5, false),
        ] {
            let mut m = MixParams::default();
            m.rough = 0.40;
            m.cone = 8;
            m.feather_px = 1.0;
            m.truth_cone = TK;
            m.sky_if_up = true;
            m.planar_w = w;
            m.alb_w = aw;
            if fb == "平面" {
                m.fb = depth_contract::hybrid::Fb::Planar;
            }
            let mut pan = MirrorPanels::new(BW, BH);
            let mut sh = shade;
            let st = if aw {
                measure_rough_mix_alb(
                    &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
                    Some(&pv), Some(&map), Some(&alb_map), &mut pan,
                )
            } else {
                measure_rough_mix_fb(
                    &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
                    Some(&pv), Some(&map), &mut pan,
                )
            };

            // 左半（亮）/ 右半（暗）分开
            let (mut nl, mut dl, mut nd, mut dd) = (0.0f64, 1e-12f64, 0.0f64, 1e-12f64);
            let (mut sw, mut swn) = (0.0f64, 0usize);
            for i in 0..BW * BH {
                if gi.prim[i] != 0 {
                    continue;
                }
                let a = luma(pan.par[i]) as f64;
                let b = luma(pan.truth[i]) as f64;
                if sg_of(gi.pos[i]) < 0.0 {
                    nl += (a - b).abs();
                    dl += b;
                } else {
                    nd += (a - b).abs();
                    dd += b;
                    sw += (((0.30f32 - alb_dark) / 0.10).clamp(0.0, 1.0)) as f64;
                    swn += 1;
                }
            }
            let err_light = (nl / dl * 100.0) as f32;
            let err_dark = (nd / dd * 100.0) as f32;

            // 边界残差：albedo 边界两侧相邻像素，|hyb_i−hyb_j| 比 |truth_i−truth_j| 多出来多少
            let mut br: Vec<f64> = Vec::new();
            let mut tr: Vec<f64> = Vec::new();
            for y in 0..BH {
                for x in 0..BW {
                    let i = y * BW + x;
                    if gi.prim[i] != 0 {
                        continue;
                    }
                    for (dx, dy) in [(1usize, 0usize), (0, 1)] {
                        if x + dx >= BW || y + dy >= BH {
                            continue;
                        }
                        let j = (y + dy) * BW + (x + dx);
                        if gi.prim[j] != 0 {
                            continue;
                        }
                        let si = sg_of(gi.pos[i]);
                        let sj = sg_of(gi.pos[j]);
                        if (si > 0.0) == (sj > 0.0) {
                            continue;
                        }
                        let hd = (luma(pan.par[i]) as f64 - luma(pan.par[j]) as f64).abs();
                        let td = (luma(pan.truth[i]) as f64 - luma(pan.truth[j]) as f64).abs();
                        br.push((hd - td).abs());
                        tr.push(td);
                    }
                }
            }
            let bp = pct95(&br);
            let tp = pct95(&tr).max(1e-9);
            let ratio = st.seam_p95 / st.truth_seam_p95.max(1e-9);
            let wmean = if swn > 0 { sw / swn as f64 } else { 0.0 };

            println!(
                "  {:<6.2} {:<10} {:>7.1} {:>7.1} {:>9.1} {:>8.1} {:>6.2}× {:>7.2} {:>7.0}",
                alb_dark, mech, st.pct, st.err, err_dark, err_light, ratio, bp / tp, st.ms
            );
            lines.push(format!(
                "{:.2},{},{:.1},{:.1},{:.1},{:.1},{:.2},{:.2},{:.2},{}",
                alb_dark, mech, st.pct, st.err, err_dark, err_light, ratio, bp / tp, wmean,
                st.ms as u64
            ));
            if (alb_dark - 0.52).abs() < 1e-6 || (alb_dark - 0.05).abs() < 1e-6 {
                imgs.push((format!("a{:.2} {mech}", alb_dark), pan.truth.clone(), pan.par.clone()));
            }
        }
    }

    let mut mx = 1e-6f32;
    for (_, t, _) in &imgs {
        for i in 0..BW * BH {
            mx = mx.max(luma(t[i]));
        }
    }
    let rows = imgs.len();
    let mut buf = vec![0u8; BW * rows * BH * 3 * 2];
    for (ri, (_, t, h)) in imgs.iter().enumerate() {
        for (ci, src) in [t, h].iter().enumerate() {
            for y in 0..BH {
                for x in 0..BW {
                    let c = src[y * BW + x];
                    let px = ((ri * BH + y) * BW * 2 + ci * BW + x) * 3;
                    let v = |f: f32| -> u8 {
                        ((depth_contract::gi::luma(V3::new(f, f, f)) / mx).clamp(0.0, 1.0) * 255.0)
                            as u8
                    };
                    buf[px] = v(c.x);
                    buf[px + 1] = v(c.y);
                    buf[px + 2] = v(c.z);
                }
            }
        }
    }
    depth_contract::png::write_rgb(&out_dir.join("pw_strip.png"), BW * 2, BH * rows, &buf)?;
    let mut csv = String::new();
    for l in &lines {
        csv.push_str(l);
        csv.push('\n');
    }
    std::fs::write(out_dir.join("pw.csv"), csv)?;
    println!("  已写 pw_strip.png / pw.csv");
    Ok(())
}

fn pct95(v: &[f64]) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    s[(((s.len() - 1) as f64) * 0.95).round() as usize]
}

fn jw_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
use depth_contract::hybrid::{measure_rough_mix_alb, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const TK: usize = 16;

    println!("===== 第二十八格：albedo × rough 联合权重 =====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);

    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pc = V3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let pn = V3::new(0.0, 1.0, 0.0);
    let prm = SsrParams::default();

    println!(
        "  {:<6} {:<6} {:<7} {:>7} {:>7} {:>9} {:>7} {:>7}",
        "albedo", "rough", "机制", "误差", "暗半", "亮半", "缝比值", "界残差"
    );
    let mut lines = vec!["alb,rough,mech,err,err_dark,err_light,ratio,boundary,ms".to_string()];
    let mut rows_img: Vec<(String, Vec<Vec<V3>>)> = Vec::new();

    for &(alb_dark, rough) in &[
        (0.52f32, 0.10f32),
        (0.22, 0.10),
        (0.05, 0.10),
        (0.22, 0.40),
        (0.05, 0.40),
    ] {
        let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
            let sg = sg_of(q);
            let alb = if prim == 0 && sg > 0.0 {
                V3::new(alb_dark, alb_dark, alb_dark + 0.01)
            } else {
                s.prims[prim].albedo
            };
            let e = s.sun_irradiance(q, nq, 1, rng);
            let ee = env(q, nq);
            let ei = s.gather(q, nq);
            V3::new(
                alb.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
                alb.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
                alb.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
            )
        };
        let mut sh0 = shade;
        let (cube, _p) = capture_gi(&s, pc, 48, &mut sh0);
        let mut shp = shade;
        let (pv, _pms, _sk) = planar_view_flip(&cam, &s, V3::new(0.0, 0.0, 0.0), pn, &mut shp, 2);

        let mut alb_map = vec![0.0f32; BW * BH];
        for i in 0..BW * BH {
            alb_map[i] = if sg_of(gi.pos[i]) > 0.0 {
                alb_dark
            } else {
                luma(s.prims[0].albedo)
            };
        }
        let map = vec![rough; BW * BH];

        let mut truth_img: Option<Vec<V3>> = None;
        let mut arms_img: Vec<Vec<V3>> = Vec::new();
        for (mech, mode) in [("探针", "p"), ("平面", "f"), ("alb权重", "a"), ("联合", "j")] {
            let mut m = MixParams::default();
            m.rough = rough;
            m.cone = 8;
            m.feather_px = 1.0;
            m.truth_cone = TK;
            m.sky_if_up = true;
            match mode {
                "p" => {}
                "f" => {
                    m.fb = depth_contract::hybrid::Fb::Planar;
                    m.planar_w = 1.0;
                }
                "a" => m.alb_w = true,
                _ => m.joint_w = true,
            }
            let mut pan = MirrorPanels::new(BW, BH);
            let mut sh = shade;
            let st = measure_rough_mix_alb(
                &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
                Some(&pv), Some(&map), Some(&alb_map), &mut pan,
            );

            let (mut nl, mut dl, mut nd, mut dd) = (0.0f64, 1e-12f64, 0.0f64, 1e-12f64);
            for i in 0..BW * BH {
                if gi.prim[i] != 0 {
                    continue;
                }
                let a = luma(pan.par[i]) as f64;
                let b = luma(pan.truth[i]) as f64;
                if sg_of(gi.pos[i]) < 0.0 {
                    nl += (a - b).abs();
                    dl += b;
                } else {
                    nd += (a - b).abs();
                    dd += b;
                }
            }
            let mut br: Vec<f64> = Vec::new();
            let mut tr: Vec<f64> = Vec::new();
            for y in 0..BH {
                for x in 0..BW {
                    let i = y * BW + x;
                    if gi.prim[i] != 0 {
                        continue;
                    }
                    for (dx, dy) in [(1usize, 0usize), (0, 1)] {
                        if x + dx >= BW || y + dy >= BH {
                            continue;
                        }
                        let j = (y + dy) * BW + (x + dx);
                        if gi.prim[j] != 0 {
                            continue;
                        }
                        if (sg_of(gi.pos[i]) > 0.0) == (sg_of(gi.pos[j]) > 0.0) {
                            continue;
                        }
                        let hd = (luma(pan.par[i]) as f64 - luma(pan.par[j]) as f64).abs();
                        let td = (luma(pan.truth[i]) as f64 - luma(pan.truth[j]) as f64).abs();
                        br.push((hd - td).abs());
                        tr.push(td);
                    }
                }
            }
            let ratio = st.seam_p95 / st.truth_seam_p95.max(1e-9);
            println!(
                "  {:<6.2} {:<6.2} {:<7} {:>7.1} {:>7.1} {:>9.1} {:>6.2}× {:>7.2}",
                alb_dark, rough, mech, st.err, nd / dd * 100.0, nl / dl * 100.0, ratio,
                pct95(&br) / pct95(&tr).max(1e-9)
            );
            lines.push(format!(
                "{:.2},{:.2},{},{:.1},{:.1},{:.1},{:.2},{:.2},{}",
                alb_dark, rough, mech, st.err, nd / dd * 100.0, nl / dl * 100.0, ratio,
                pct95(&br) / pct95(&tr).max(1e-9), st.ms as u64
            ));
            if truth_img.is_none() {
                truth_img = Some(pan.truth.clone());
            }
            arms_img.push(pan.par.clone());
        }
        let mut row = vec![truth_img.unwrap()];
        row.extend(arms_img.into_iter());
        rows_img.push((format!("a{alb_dark:.2} r{rough:.2}"), row));
    }

    let mut mx = 1e-6f32;
    for (_, row) in &rows_img {
        for i in 0..BW * BH {
            mx = mx.max(luma(row[0][i]));
        }
    }
    let rows = rows_img.len();
    let cols = 5usize;
    let mut buf = vec![0u8; BW * cols * rows * BH * 3];
    for (ri, (_, row)) in rows_img.iter().enumerate() {
        for (ci, src) in row.iter().enumerate() {
            for y in 0..BH {
                for x in 0..BW {
                    let c = src[y * BW + x];
                    let px = ((ri * BH + y) * BW * cols + ci * BW + x) * 3;
                    let v = |f: f32| -> u8 {
                        ((depth_contract::gi::luma(V3::new(f, f, f)) / mx).clamp(0.0, 1.0) * 255.0)
                            as u8
                    };
                    buf[px] = v(c.x);
                    buf[px + 1] = v(c.y);
                    buf[px + 2] = v(c.z);
                }
            }
        }
    }
    depth_contract::png::write_rgb(&out_dir.join("jw_strip.png"), BW * cols, BH * rows, &buf)?;
    let mut csv = String::new();
    for l in &lines {
        csv.push_str(l);
        csv.push('\n');
    }
    std::fs::write(out_dir.join("jw.csv"), csv)?;
    println!("  已写 jw_strip.png / jw.csv");
    Ok(())
}

fn er_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_alb, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const ALB: f32 = 0.52;
    const ROUGH: f32 = 0.10;

    println!("===== 第二十九格：拆 7% 地板（rough 0.10 的误差归因）=====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };

    let cam = base_camera(BW, BH);
    let pc = V3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let pn = V3::new(0.0, 1.0, 0.0);

    let mut gi_once: Option<depth_contract::gi::GiImage> = None;

    println!(
        "  {:<14} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7} {:>6} {:>6} {:>6}",
        "臂", "误差", "暗半", "亮半", "界残差", "hh%", "off%", "exh%", "pct", "ms"
    );
    let mut lines = vec![
        "arm,err,err_dark,err_light,boundary,hit_pct,off_pct,exh_pct,pct,ms".to_string(),
    ];
    let mut imgs: Vec<(String, Vec<V3>, Vec<V3>)> = Vec::new();

    // 每个臂：(名字, 太阳 spp, 真值锥, 近似锥, 捕获分辨率, 探针栅格, SSR 步数, 兜底模式)
    let arms: [(&str, usize, usize, usize, usize, usize, usize, &str); 9] = [
        ("基线 联合", 1, 16, 8, 48, 128, 64, "联合"),
        ("太阳 spp 16", 16, 16, 8, 48, 128, 64, "联合"),
        ("真值锥 64", 1, 64, 8, 48, 128, 64, "联合"),
        ("近似锥 32", 1, 16, 32, 48, 128, 64, "联合"),
        ("捕获 96²", 1, 16, 8, 96, 128, 64, "联合"),
        ("栅格 192", 1, 16, 8, 48, 192, 64, "联合"),
        ("无 SSR", 1, 16, 8, 48, 128, 0, "联合"),
        ("纯平面·无 SSR", 1, 16, 8, 48, 128, 0, "平面"),
        ("探针·无 SSR", 1, 16, 8, 48, 128, 0, "探针"),
    ];

    for (name, sunspp, tcone, cone, cap, gres, steps, mode) in arms {
        let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
        let mut grid = P::Grid::build(
            &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], gres,
            Variant::Black,
        );
        grid.fix_entombed(&tris);
        let env = |p: V3, n: V3| grid.at(p, n);
        let mut s = GiScene::corner_detail(1);
        s.gather_cull = 0.0;
        s.build_bounce_env(1, 4, &env);

        let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
            let sg = sg_of(q);
            let alb = if prim == 0 && sg > 0.0 {
                V3::new(ALB, ALB, ALB + 0.01)
            } else {
                s.prims[prim].albedo
            };
            let e = s.sun_irradiance(q, nq, sunspp, rng);
            let ee = env(q, nq);
            let ei = s.gather(q, nq);
            V3::new(
                alb.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
                alb.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
                alb.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
            )
        };
        let mut sh0 = shade;
        let (cube, _p) = capture_gi(&s, pc, cap, &mut sh0);
        let mut shp = shade;
        let (pv, _pms, _sk) = planar_view_flip(&cam, &s, V3::new(0.0, 0.0, 0.0), pn, &mut shp, 2);

        if gi_once.is_none() {
            let gi0 = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| V3::new(0.0, 0.0, 0.0));
            gi_once = Some(gi0);
        }
        let gi = gi_once.as_ref().unwrap();

        let mut alb_map = vec![ALB; BW * BH];
        for i in 0..BW * BH {
            if sg_of(gi.pos[i]) <= 0.0 {
                alb_map[i] = luma(s.prims[0].albedo);
            }
        }
        let map = vec![ROUGH; BW * BH];

        let mut prm = SsrParams::default();
        prm.steps = steps;

        let mut m = MixParams::default();
        m.rough = ROUGH;
        m.cone = cone;
        m.feather_px = 1.0;
        m.truth_cone = tcone;
        m.sky_if_up = true;
        match mode {
            "平面" => {
                m.fb = depth_contract::hybrid::Fb::Planar;
                m.planar_w = 1.0;
            }
            "探针" => {}
            _ => m.joint_w = true,
        }
        let mut pan = MirrorPanels::new(BW, BH);
        let mut sh = shade;
        let st = measure_rough_mix_alb(
            &cam, &s, gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
            Some(&pv), Some(&map), Some(&alb_map), &mut pan,
        );

        let (mut nl, mut dl, mut nd, mut dd) = (0.0f64, 1e-12f64, 0.0f64, 1e-12f64);
        for i in 0..BW * BH {
            if gi.prim[i] != 0 {
                continue;
            }
            let a = luma(pan.par[i]) as f64;
            let b = luma(pan.truth[i]) as f64;
            if sg_of(gi.pos[i]) < 0.0 {
                nl += (a - b).abs();
                dl += b;
            } else {
                nd += (a - b).abs();
                dd += b;
            }
        }
        let mut br: Vec<f64> = Vec::new();
        let mut tr: Vec<f64> = Vec::new();
        for y in 0..BH {
            for x in 0..BW {
                let i = y * BW + x;
                if gi.prim[i] != 0 {
                    continue;
                }
                for (dx, dy) in [(1usize, 0usize), (0, 1)] {
                    if x + dx >= BW || y + dy >= BH {
                        continue;
                    }
                    let j = (y + dy) * BW + (x + dx);
                    if gi.prim[j] != 0 {
                        continue;
                    }
                    if (sg_of(gi.pos[i]) > 0.0) == (sg_of(gi.pos[j]) > 0.0) {
                        continue;
                    }
                    let hd = (luma(pan.par[i]) as f64 - luma(pan.par[j]) as f64).abs();
                    let td = (luma(pan.truth[i]) as f64 - luma(pan.truth[j]) as f64).abs();
                    br.push((hd - td).abs());
                    tr.push(td);
                }
            }
        }
        let tot = (st.ssr_hit + st.ssr_off + st.ssr_exh).max(1) as f64;
        println!(
            "  {:<14} {:>7.2} {:>7.2} {:>7.2} {:>7.2} {:>7.1} {:>7.1} {:>7.1} {:>6.1} {:>6.0}",
            name, st.err, nd / dd * 100.0, nl / dl * 100.0,
            pct95(&br) / pct95(&tr).max(1e-9),
            st.ssr_hit as f64 / tot * 100.0, st.ssr_off as f64 / tot * 100.0,
            st.ssr_exh as f64 / tot * 100.0, st.pct, st.ms
        );
        println!(
            "        └ 命中 {:>5} 个 {:>6.2}% ｜ 兜底 {:>5} 个 {:>6.2}% ｜ 混合 {:>5} 个 {:>6.2}%",
            st.n_hit, st.err_hit, st.n_fb, st.err_fb, st.n_mix, st.err_mix
        );
        lines.push(format!(
            "{},{:.2},{:.2},{:.2},{:.2},{:.1},{:.1},{:.1},{:.1},{}",
            name, st.err, nd / dd * 100.0, nl / dl * 100.0,
            pct95(&br) / pct95(&tr).max(1e-9),
            st.ssr_hit as f64 / tot * 100.0, st.ssr_off as f64 / tot * 100.0,
            st.ssr_exh as f64 / tot * 100.0, st.pct, st.ms as u64
        ));
        imgs.push((format!("{name}"), pan.truth.clone(), pan.par.clone()));
    }

    let mut mx = 1e-6f32;
    for (_, t, _) in &imgs {
        for i in 0..BW * BH {
            mx = mx.max(luma(t[i]));
        }
    }
    let cols = 3usize;
    let rows = (imgs.len() + cols - 1) / cols;
    let mut buf = vec![0u8; BW * cols * rows * BH * 2 * 3];
    for (ri, (_, t, h)) in imgs.iter().enumerate() {
        let yy = (ri / cols) * BH;
        let xx = (ri % cols) * BW * 2;
        for (ci, src) in [t, h].iter().enumerate() {
            for y in 0..BH {
                for x in 0..BW {
                    let c = src[y * BW + x];
                    let px = ((yy + y) * BW * cols * 2 + xx + ci * BW + x) * 3;
                    let v = |f: f32| -> u8 {
                        ((depth_contract::gi::luma(V3::new(f, f, f)) / mx).clamp(0.0, 1.0) * 255.0)
                            as u8
                    };
                    buf[px] = v(c.x);
                    buf[px + 1] = v(c.y);
                    buf[px + 2] = v(c.z);
                }
            }
        }
    }
    depth_contract::png::write_rgb(&out_dir.join("errfloor_strip.png"), BW * cols * 2, BH * rows, &buf)?;
    let mut csv = String::new();
    for l in &lines {
        csv.push_str(l);
        csv.push('\n');
    }
    std::fs::write(out_dir.join("errfloor.csv"), csv)?;
    println!("  已写 errfloor_strip.png / errfloor.csv");
    Ok(())
}

fn hit15_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::rough::ggx_reflect;
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::{trace_ssr_dir, SsrParams};

    const BW: usize = 160;
    const BH: usize = 120;
    const K: usize = 8;

    println!("===== 第三十格：命中桶 15% 的机制（同方向 SSR vs 解析 / 锥跨边）=====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env_at = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env_at);

    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| V3::new(0.0, 0.0, 0.0));
    let prm = SsrParams::default();
    let pn = V3::new(0.0, 1.0, 0.0);
    let alpha_g = (0.10f32 * 0.10).max(1e-4);
    let o_lift = 1e-4f32;

    let mut csv = String::new();
    csv.push_str("alb,cross,n,err_same_pct,cone_spread_pct,err_vs_direct\n");
    let mut buf = vec![0u8; BW * 2 * BH * 2 * 3];
    let mut rowy = 0usize;

    for &alb_dark in &[0.52f32, 0.05] {
        let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
            let a = if prim == 0 && sg_of(q) > 0.0 {
                V3::new(alb_dark, alb_dark, alb_dark + 0.01)
            } else {
                s.prims[prim].albedo
            };
            let e = s.sun_irradiance(q, nq, 1, rng);
            let ee = env_at(q, nq);
            let ei = s.gather(q, nq);
            V3::new(
                a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
                a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
                a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
            )
        };

        let mut e_same = vec![0.0f64; BW * BH];
        let mut e_cone = vec![0.0f64; BW * BH];
        let mut e_dir = vec![0.0f64; BW * BH];
        let mut cross = vec![0usize; BW * BH];
        let mut truth = vec![0.0f64; BW * BH];
        let (mut hitn, mut nsr_nonhit) = (0usize, 0usize);

        let mut rng = Rng(0x3a17);
        for i in 0..BW * BH {
            if gi.prim[i] != 0 || gi.normal[i].dot(pn) < 0.9 {
                continue;
            }
            let p = gi.pos[i];
            let nn = gi.normal[i];
            let v = (p - cam.eye).normalize();
            let o = p + nn * o_lift;
            let sg_px = sg_of(p) > 0.0;

            let mut dir_acc = V3::new(0.0, 0.0, 0.0);
            let mut ssr_acc = V3::new(0.0, 0.0, 0.0);
            let mut ana_acc = V3::new(0.0, 0.0, 0.0);
            let mut ana_first: Option<V3> = None;
            let mut n_ssr = 0usize;
            let mut n_ana = 0usize;

            for si in 0..K {
                let r = ggx_reflect(&mut rng, nn, v, alpha_g)
                    .unwrap_or_else(|| (v - nn * (2.0 * v.dot(nn))).normalize());
                if let Some(h) = s.trace(o, r) {
                    let c = shade(h.p, h.n, h.prim, &mut rng);
                    let a_dir = if h.prim == 0 && sg_of(h.p) > 0.0 {
                        V3::new(alb_dark, alb_dark, alb_dark + 0.01)
                    } else {
                        s.prims[h.prim].albedo
                    };
                    let e_dir_o = s.sun_irradiance(h.p, h.n, 1, &mut rng);
                    dir_acc = dir_acc + V3::new(
                        a_dir.x / std::f32::consts::PI * e_dir_o.x,
                        a_dir.y / std::f32::consts::PI * e_dir_o.y,
                        a_dir.z / std::f32::consts::PI * e_dir_o.z,
                    );
                    ana_acc = ana_acc + c;
                    n_ana += 1;
                    if (sg_of(h.p) > 0.0) != sg_px {
                        cross[i] += 1;
                    }
                    if ana_first.is_none() {
                        ana_first = Some(c);
                    }
                }
                if let Ok(h) = trace_ssr_dir(&cam, &gi, p, nn, r, &prm) {
                    ssr_acc = ssr_acc + h.color;
                    n_ssr += 1;
                }
            }
            if n_ssr == 0 {
                nsr_nonhit += 1;
                continue;
            }
            if n_ana == 0 {
                continue;
            }
            hitn += 1;
            let sm = ssr_acc * (1.0 / n_ssr as f32);
            let am = ana_acc * (1.0 / n_ana as f32);
            let af = ana_first.unwrap();
            e_same[i] = (luma(sm) as f64 - luma(am) as f64).abs();
            e_cone[i] = (luma(am) as f64 - luma(af) as f64).abs();
            let dm = dir_acc * (1.0 / n_ana as f32);
            e_dir[i] = (luma(sm) as f64 - luma(dm) as f64).abs();
            truth[i] = luma(am) as f64;
        }

        let (mut s1, mut t1, mut n1) = (0.0f64, 1e-12f64, 0usize);
        let (mut s2, mut t2, mut n2) = (0.0f64, 1e-12f64, 0usize);
        let (mut c1, mut c2) = (0.0f64, 0.0f64);
        let (mut d1, mut d2) = (0.0f64, 0.0f64);
        for i in 0..BW * BH {
            if truth[i] <= 0.0 {
                continue;
            }
            if cross[i] > 0 {
                s1 += e_same[i];
                t1 += truth[i];
                n1 += 1;
                c1 += e_cone[i];
                d1 += e_dir[i];
            } else {
                s2 += e_same[i];
                t2 += truth[i];
                n2 += 1;
                c2 += e_cone[i];
                d2 += e_dir[i];
            }
        }
        let same_cross = s1 / t1 * 100.0;
        let same_clear = s2 / t2 * 100.0;
        let cone_cross = if n1 > 0 { c1 / n1 as f64 / (t1 / n1 as f64) * 100.0 } else { 0.0 };
        let cone_clear = if n2 > 0 { c2 / n2 as f64 / (t2 / n2 as f64) * 100.0 } else { 0.0 };
        let dir_cross = if t1 > 1e-12 { d1 / t1 * 100.0 } else { 0.0 };
        let dir_clear = if t2 > 1e-12 { d2 / t2 * 100.0 } else { 0.0 };

        println!("  -- 暗半 albedo {:.2}（命中 {} px，SSR 零命中 {} px）", alb_dark, hitn, nsr_nonhit);
        println!(
            "   锥跨边 {:>5} px：同方向差 {:>5.2}% ｜ 锥均值 vs 单射线 {:>5.2}%",
            n1, same_cross, cone_cross
        );
        println!(
            "   锥未跨边 {:>5} px：同方向差 {:>5.2}% ｜ 锥均值 vs 单射线 {:>5.2}%",
            n2, same_clear, cone_clear
        );
        println!(
            "   ↳ 同一批像素，SSR vs \"只直射\"解析：跨边 {:.2}% ｜ 未跨边 {:.2}%",
            dir_cross, dir_clear
        );
        csv.push_str(&format!("{:.2},cross,{},{:.2},{:.2},{:.2}\n", alb_dark, n1, same_cross, cone_cross, dir_cross));
        csv.push_str(&format!("{:.2},clear,{},{:.2},{:.2},{:.2}\n", alb_dark, n2, same_clear, cone_clear, dir_clear));

        // 图：上半 = |SSR−解析| 灰度（按 alb .52 那组归一），下半 = 跨边标记
        let mut mx = 1e-6f64;
        for i in 0..BW * BH {
            mx = mx.max(e_same[i]);
        }
        let base_y = rowy * BH;
        for y in 0..BH {
            for x in 0..BW {
                let i = y * BW + x;
                let val = ((e_same[i] / mx).clamp(0.0, 1.0) * 255.0) as u8;
                let px = ((base_y + y) * BW * 2 + x) * 3;
                buf[px] = val;
                buf[px + 1] = val;
                buf[px + 2] = val;
                let flagc = if cross[i] > 0 { 255u8 } else { (e_cone[i] * 255.0).min(255.0) as u8 };
                let px2 = ((base_y + y) * BW * 2 + BW + x) * 3;
                buf[px2] = flagc;
                buf[px2 + 1] = (val / 2).min(255);
                buf[px2 + 2] = 0;
            }
        }
        rowy += 1;
    }

    depth_contract::png::write_rgb(&out_dir.join("hit15_strip.png"), BW * 2, BH * rowy, &buf)?;
    std::fs::write(out_dir.join("hit15.csv"), csv)?;
    println!("  已写 hit15_strip.png / hit15.csv");
    Ok(())
}

fn res31_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::rough::ggx_reflect;
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::{trace_ssr_dir, SsrParams};

    const K: usize = 8;
    const ALB: f32 = 0.05;

    println!("===== 第三十一格：分辨率假设（像素级取色 vs 深度重建）=====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env_at = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env_at);

    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };

    let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
        let a = if prim == 0 && sg_of(q) > 0.0 {
            V3::new(ALB, ALB, ALB + 0.01)
        } else {
            s.prims[prim].albedo
        };
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env_at(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };

    let prm = SsrParams::default();
    let pn = V3::new(0.0, 1.0, 0.0);
    let alpha_g = (0.10f32 * 0.10).max(1e-4);

    let mut csv = String::new();
    csv.push_str("res,n,err_same_pct,cone_pct,cross_share_pct,srr_nonhit_pct,ms\n");
    println!("  {:<8} {:>8} {:>10} {:>9} {:>8} {:>10}", "分辨率", "命中px", "同方向差", "锥均值", "跨边占比", "SSR零命中");

    for &(bw, bh) in &[(160usize, 120usize), (320, 240), (480, 360)] {
        let cam = base_camera(bw, bh);
        let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| V3::new(0.0, 0.0, 0.0));
        let t0 = std::time::Instant::now();

        let mut e_same = vec![0.0f64; bw * bh];
        let mut e_cone = vec![0.0f64; bw * bh];
        let mut cross = vec![0usize; bw * bh];
        let mut truth = vec![0.0f64; bw * bh];
        let (mut hitn, mut missn) = (0usize, 0usize);

        let mut rng = Rng(0x3a17);
        for i in 0..bw * bh {
            if gi.prim[i] != 0 || gi.normal[i].dot(pn) < 0.9 {
                continue;
            }
            let p = gi.pos[i];
            let nn = gi.normal[i];
            let v = (p - cam.eye).normalize();
            let o = p + nn * 1e-4;
            let sg_px = sg_of(p) > 0.0;
            let mut ssr_acc = V3::new(0.0, 0.0, 0.0);
            let mut ana_acc = V3::new(0.0, 0.0, 0.0);
            let mut ana_first: Option<V3> = None;
            let (mut n_ssr, mut n_ana) = (0usize, 0usize);
            for _ in 0..K {
                let r = ggx_reflect(&mut rng, nn, v, alpha_g)
                    .unwrap_or_else(|| (v - nn * (2.0 * v.dot(nn))).normalize());
                if let Some(h) = s.trace(o, r) {
                    let c = shade(h.p, h.n, h.prim, &mut rng);
                    ana_acc = ana_acc + c;
                    n_ana += 1;
                    if (sg_of(h.p) > 0.0) != sg_px {
                        cross[i] += 1;
                    }
                    if ana_first.is_none() {
                        ana_first = Some(c);
                    }
                }
                if let Ok(h) = trace_ssr_dir(&cam, &gi, p, nn, r, &prm) {
                    ssr_acc = ssr_acc + h.color;
                    n_ssr += 1;
                }
            }
            if n_ssr == 0 {
                missn += 1;
                continue;
            }
            if n_ana == 0 {
                continue;
            }
            hitn += 1;
            let sm = ssr_acc * (1.0 / n_ssr as f32);
            let am = ana_acc * (1.0 / n_ana as f32);
            e_same[i] = (luma(sm) as f64 - luma(am) as f64).abs();
            e_cone[i] = (luma(am) as f64 - luma(ana_first.unwrap()) as f64).abs();
            truth[i] = luma(am) as f64;
        }

        let (mut sa, mut ta, mut ca, mut cn) = (0.0f64, 1e-12f64, 0.0f64, 0usize);
        for i in 0..bw * bh {
            if truth[i] <= 0.0 {
                continue;
            }
            sa += e_same[i];
            ta += truth[i];
            ca += e_cone[i];
            if cross[i] > 0 {
                cn += 1;
            }
        }
        let same = sa / ta * 100.0;
        let cone = ca / hitn.max(1) as f64 / (ta / hitn.max(1) as f64) * 100.0;
        let cshare = cn as f64 / hitn.max(1) as f64 * 100.0;
        let miss = missn as f64 / (hitn + missn).max(1) as f64 * 100.0;
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        println!(
            "  {:<8} {:>8} {:>9.2}% {:>8.2}% {:>7.1}% {:>9.1}%",
            format!("{bw}x{bh}"), hitn, same, cone, cshare, miss
        );
        csv.push_str(&format!(
            "{bw}x{bh},{},{:.2},{:.2},{:.1},{:.1},{}\n",
            hitn, same, cone, cshare, miss, ms as u64
        ));
    }

    std::fs::write(out_dir.join("res31.csv"), csv)?;
    println!("  已写 res31.csv");
    Ok(())
}

fn hitpos_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::rough::ggx_reflect;
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::{trace_ssr_dir, SsrParams};

    const BW: usize = 160;
    const BH: usize = 120;
    const K: usize = 8;
    const ALB: f32 = 0.05;

    println!("===== 第三十二格：命中点位置偏差（SSR 命中点 vs 解析命中点）=====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env_at = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env_at);

    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };

    let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
        let a = if prim == 0 && sg_of(q) > 0.0 {
            V3::new(ALB, ALB, ALB + 0.01)
        } else {
            s.prims[prim].albedo
        };
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env_at(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };

    let shade2 = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> (V3, V3) {
        let a = if prim == 0 && sg_of(q) > 0.0 {
            V3::new(ALB, ALB, ALB + 0.01)
        } else {
            s.prims[prim].albedo
        };
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env_at(q, nq);
        let ei = s.gather(q, nq);
        let mk = |x: f32| a.x / std::f32::consts::PI * x;
        (
            V3::new(
                mk(e.x + ee.x + ei.x),
                a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
                a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
            ),
            V3::new(
                mk(e.x + ei.x),
                a.y / std::f32::consts::PI * (e.y + ei.y),
                a.z / std::f32::consts::PI * (e.z + ei.z),
            ),
        )
    };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| V3::new(0.0, 0.0, 0.0));
    let prm = SsrParams::default();
    let pn = V3::new(0.0, 1.0, 0.0);
    let alpha_g = (0.10f32 * 0.10).max(1e-4);

    // 逐方向配对：解析命中点、SSR 命中点（p + r·t）、两侧颜色
    let mut d: Vec<f64> = Vec::new();
    let mut rel: Vec<f64> = Vec::new();
    let mut rel_ne: Vec<f64> = Vec::new();
    let mut pairs = 0usize;
    let mut rng = Rng(0x3a17);
    for i in 0..BW * BH {
        if gi.prim[i] != 0 || gi.normal[i].dot(pn) < 0.9 {
            continue;
        }
        let p = gi.pos[i];
        let nn = gi.normal[i];
        let v = (p - cam.eye).normalize();
        let o = p + nn * 1e-4;
        for _ in 0..K {
            let r = ggx_reflect(&mut rng, nn, v, alpha_g)
                .unwrap_or_else(|| (v - nn * (2.0 * v.dot(nn))).normalize());
            let (hp, ac, ac_ne) = match s.trace(o, r) {
                Some(h) => {
                    let (f, ne) = shade2(h.p, h.n, h.prim, &mut rng);
                    (h.p, f, ne)
                }
                None => continue,
            };
            if let Ok(sh) = trace_ssr_dir(&cam, &gi, p, nn, r, &prm) {
                let sp = p + r * sh.t;
                d.push((sp - hp).length() as f64);
                let al = luma(ac) as f64;
                rel.push(((luma(sh.color) as f64) - al).abs() / al.max(1e-6));
                let nl = luma(ac_ne) as f64;
                rel_ne.push(((luma(sh.color) as f64) - nl).abs() / nl.max(1e-6));
                pairs += 1;
            }
        }
    }

    println!("  配对 {} 条射线（解析命中且 SSR 命中）", pairs);
    let q = |v: &[f64], p: f64| -> f64 {
        let mut c = v.to_vec();
        c.sort_by(|a, b| a.partial_cmp(b).unwrap());
        c[(((c.len() - 1) as f64) * p).round() as usize]
    };
    println!(
        "  命中点距离（m）：p50 {:.3} / p90 {:.3} / p95 {:.3} / 最大 {:.2}",
        q(&d, 0.50), q(&d, 0.90), q(&d, 0.95), q(&d, 1.0)
    );
    println!(
        "  颜色相对差：p50 {:.1}% / p90 {:.1}% / p95 {:.1}%",
        q(&rel, 0.50) * 100.0, q(&rel, 0.90) * 100.0, q(&rel, 0.95) * 100.0
    );
    let ne_mean = rel_ne.iter().sum::<f64>() / rel_ne.len().max(1) as f64;
    println!(
        "  对照：SSR vs \"太阳+间接（去环境）\"：均值 {:.1}% / p50 {:.1}% / p95 {:.1}%",
        ne_mean * 100.0, q(&rel_ne, 0.50) * 100.0, q(&rel_ne, 0.95) * 100.0
    );

    // 分桶：距离 → 颜色差（含每桶的误差贡献占比）
    let bins = [(0.0f64, 0.01f64), (0.01, 0.05), (0.05, 0.20), (0.20, 1e9)];
    let mut csv = String::new();
    csv.push_str("d_lo,d_hi,n,rel_mean_pct,share_pct,corr\n");
    let total_rel: f64 = rel.iter().sum();
    println!("  {:<14} {:>8} {:>10} {:>9}", "距离桶(m)", "射线", "颜色差", "误差占比");
    for (lo, hi) in bins {
        let mut n = 0usize;
        let mut sr = 0.0f64;
        for k in 0..d.len() {
            if d[k] >= lo && d[k] < hi {
                n += 1;
                sr += rel[k];
            }
        }
        let mean = if n > 0 { sr / n as f64 } else { 0.0 };
        let share = if total_rel > 0.0 { sr / total_rel * 100.0 } else { 0.0 };
        println!(
            "  {:<14} {:>8} {:>9.2}% {:>8.1}%",
            format!("{lo:.2}–{hi:.2}"), n, mean * 100.0, share
        );
        csv.push_str(&format!("{lo:.2},{hi:.2},{n},{:.2},{:.1},0\n", mean * 100.0, share));
    }
    // 相关系数（距离 vs 相对颜色差）
    let n = d.len() as f64;
    let (md, mr) = (d.iter().sum::<f64>() / n, rel.iter().sum::<f64>() / n);
    let cov: f64 = d.iter().zip(rel.iter()).map(|(a, b)| (a - md) * (b - mr)).sum();
    let sd: f64 = d.iter().map(|a| (a - md).powi(2)).sum::<f64>().sqrt();
    let sr_: f64 = rel.iter().map(|b| (b - mr).powi(2)).sum::<f64>().sqrt();
    let corr = if sd > 0.0 && sr_ > 0.0 { cov / (sd * sr_) } else { 0.0 };
    println!("  皮尔逊相关（距离 vs 颜色差）= {corr:.3}");
    std::fs::write(out_dir.join("hitpos.csv"), csv)?;
    println!("  已写 hitpos.csv");
    Ok(())
}

fn reshade_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::png::write_rgb;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::rough::ggx_reflect;
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::{trace_ssr_dir, SsrParams};

    const BW: usize = 160;
    const BH: usize = 120;
    const K: usize = 8;
    const ALB: f32 = 0.05;

    println!("===== 第三十三格：命中重着色（把缺的环境项补回去）=====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env_at = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env_at);

    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };

    let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
        let a = if prim == 0 && sg_of(q) > 0.0 {
            V3::new(ALB, ALB, ALB + 0.01)
        } else {
            s.prims[prim].albedo
        };
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env_at(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| V3::new(0.0, 0.0, 0.0));
    let prm = SsrParams::default();
    let pn = V3::new(0.0, 1.0, 0.0);
    let alpha_g = (0.10f32 * 0.10).max(1e-4);

    // 三臂逐像素累加：A 原始 buf 取色 / B buf + 环境项 / C 命中点完整重着色
    let mut acc_a = vec![0.0f64; BW * BH];
    let mut acc_b = vec![0.0f64; BW * BH];
    let mut acc_c = vec![0.0f64; BW * BH];
    let mut acc_t = vec![0.0f64; BW * BH];
    let mut cnt = vec![0usize; BW * BH];
    let mut rng = Rng(0x3a17);
    for i in 0..BW * BH {
        if gi.prim[i] != 0 || gi.normal[i].dot(pn) < 0.9 {
            continue;
        }
        let p = gi.pos[i];
        let nn = gi.normal[i];
        let v = (p - cam.eye).normalize();
        let o = p + nn * 1e-4;
        for _ in 0..K {
            let r = ggx_reflect(&mut rng, nn, v, alpha_g)
                .unwrap_or_else(|| (v - nn * (2.0 * v.dot(nn))).normalize());
            let truth = match s.trace(o, r) {
                Some(h) => shade(h.p, h.n, h.prim, &mut rng),
                None => continue,
            };
            let h = match trace_ssr_dir(&cam, &gi, p, nn, r, &prm) {
                Ok(h) => h,
                Err(_) => continue,
            };
            let sp = p + r * h.t;
            let hp = gi.prim[h.idx];
            if hp >= s.prims.len() {
                continue;
            }
            let hn = gi.normal[h.idx];
            let a = if hp == 0 && sg_of(sp) > 0.0 {
                V3::new(ALB, ALB, ALB + 0.01)
            } else {
                s.prims[hp].albedo
            };
            let add = env_at(sp, hn);
            let b_color = h.color + V3::new(
                a.x / std::f32::consts::PI * add.x,
                a.y / std::f32::consts::PI * add.y,
                a.z / std::f32::consts::PI * add.z,
            );
            let c_color = shade(sp, hn, hp, &mut rng);
            acc_a[i] += luma(h.color) as f64;
            acc_b[i] += luma(b_color) as f64;
            acc_c[i] += luma(c_color) as f64;
            acc_t[i] += luma(truth) as f64;
            cnt[i] += 1;
        }
    }

    let (mut sa, mut sb, mut sc, mut st) = (0.0f64, 0.0f64, 0.0f64, 1e-12f64);
    let mut err_a = vec![0.0f32; BW * BH];
    let mut err_b = vec![0.0f32; BW * BH];
    let mut err_c = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        if cnt[i] == 0 || acc_t[i] <= 0.0 {
            continue;
        }
        let (n, t) = (cnt[i] as f64, acc_t[i]);
        sa += (acc_a[i] - t).abs();
        sb += (acc_b[i] - t).abs();
        sc += (acc_c[i] - t).abs();
        st += t;
        err_a[i] = ((acc_a[i] - t).abs() / t) as f32;
        err_b[i] = ((acc_b[i] - t).abs() / t) as f32;
        err_c[i] = ((acc_c[i] - t).abs() / t) as f32;
    }
    let (ea, eb, ec) = (sa / st * 100.0, sb / st * 100.0, sc / st * 100.0);
    println!("  {:<18} {:>10} {:>8}", "臂", "同方向差", "占比");
    println!("  {:<18} {:>9.2}% {:>7}%", "A 原始 buf 取色", ea, 100.0);
    println!("  {:<18} {:>9.2}% {:>6.0}%", "B buf + 环境项", eb, eb / ea * 100.0);
    println!("  {:<18} {:>9.2}% {:>6.0}%", "C 命中点完整重着色", ec, ec / ea * 100.0);

    let mut csv = String::from("arm,err_pct,ratio_to_A\n");
    csv.push_str(&format!("A_raw,{:.2},100\nB_plus_env,{:.2},{:.0}\nC_full,{:.2},{:.0}\n",
                           ea, eb, eb / ea * 100.0, ec, ec / ea * 100.0));
    std::fs::write(out_dir.join("reshade.csv"), csv)?;

    // 图：4 栏 2× 放大（真值 / A / B / C）
    // 图：上排 真值 | A | B | C（自动曝光），下排 三臂误差热力图（0–30% 线性）
    let sc2 = 2usize;
    let (pw, ph) = (BW * sc2, BH * sc2);
    let (fw, fh) = (pw * 4, ph * 2);
    let mut buf = vec![0u8; fw * fh * 3];
    let nz = acc_t.iter().filter(|v| **v > 0.0).count().max(1) as f64;
    let mean_t: f64 = acc_t.iter().sum::<f64>() / nz;
    let exposure = (0.40 / mean_t.max(1e-6)).min(60.0);
    let mut paint = |col: usize, row: usize, src: &[f64], scale: f64, out: &mut Vec<u8>| {
        for y in 0..ph {
            for x in 0..pw {
                let i = (y / sc2) * BW + (x / sc2);
                let v = ((src[i] * scale) as f32).clamp(0.0, 1.0);
                let g = (255.0 * v.powf(1.0 / 2.2)) as u8;
                let o = ((row * ph + y) * fw + col * pw + x) * 3;
                out[o] = g;
                out[o + 1] = g;
                out[o + 2] = g;
            }
        }
    };
    paint(0, 0, &acc_t, exposure, &mut buf);
    paint(1, 0, &acc_a, exposure, &mut buf);
    paint(2, 0, &acc_b, exposure, &mut buf);
    paint(3, 0, &acc_c, exposure, &mut buf);
    let zeros = vec![0.0f64; BW * BH];
    paint(0, 1, &zeros, 1.0, &mut buf);
    let ea64: Vec<f64> = err_a.iter().map(|v| *v as f64).collect();
    let eb64: Vec<f64> = err_b.iter().map(|v| *v as f64).collect();
    let ec64: Vec<f64> = err_c.iter().map(|v| *v as f64).collect();
    paint(1, 1, &ea64, 1.0 / 0.30, &mut buf);
    paint(2, 1, &eb64, 1.0 / 0.30, &mut buf);
    paint(3, 1, &ec64, 1.0 / 0.30, &mut buf);
    write_rgb(&out_dir.join("reshade_strip.png"), fw, fh, &buf)?;
    println!("  曝光 {exposure:.1}×；下排误差 0–30% 线性（黑=0）");
    Ok(())
}

fn reshb_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_alb_env, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const TK: usize = 16;

    println!("===== 第三十三格（b）：把重着色接进混合器，看总量 =====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);

    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pc = V3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let pn = V3::new(0.0, 1.0, 0.0);
    let prm = SsrParams::default();

    let mut shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
        let a = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };
    let (cube2, _pst) = capture_gi(&s, pc, 64, &mut shade);
    let (pv, _pms, _sk) = planar_view_flip(&cam, &s, V3::new(0.0, 0.0, 0.0), pn, &mut shade, 2);

    let alb_dark = 0.05f32;
    let mut alb_map = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        alb_map[i] = if sg_of(gi.pos[i]) > 0.0 {
            alb_dark
        } else {
            luma(s.prims[0].albedo)
        };
    }

    let mut csv = String::from("arm,rough,err_pct,err_hit,err_fb,ratio_boundary,n_hit,n_fb,ms\n");
    println!("  {:<16} {:>8} {:>9} {:>8}", "臂", "误差", "界残差", "耗时ms");

    for &rg in &[0.10f32, 0.40] {
    for (tag, reshade) in [("A 不吃环境", false), ("B 命中补环境", true)] {
        let map = vec![rg; BW * BH];
        let mut m = MixParams::default();
        m.rough = rg;
        m.cone = 8;
        m.feather_px = 1.0;
        m.truth_cone = TK;
        m.sky_if_up = true;
        m.joint_w = true;
        m.reshade = reshade;
        let mut pan = MirrorPanels::new(BW, BH);
        let mut sh = shade;
        let st = measure_rough_mix_alb_env(
            &cam, &s, &gi, &cube2, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
            Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
        );
        let mut br: Vec<f64> = Vec::new();
        let mut tr: Vec<f64> = Vec::new();
        for y in 0..BH {
            for x in 0..BW {
                let i = y * BW + x;
                if gi.prim[i] != 0 {
                    continue;
                }
                for (dx, dy) in [(1usize, 0usize), (0usize, 1usize)] {
                    if x + dx >= BW || y + dy >= BH {
                        continue;
                    }
                    let j = (y + dy) * BW + (x + dx);
                    if gi.prim[j] != 0 {
                        continue;
                    }
                    if (sg_of(gi.pos[i]) > 0.0) == (sg_of(gi.pos[j]) > 0.0) {
                        continue;
                    }
                    br.push((luma(pan.par[i]) as f64 - luma(pan.par[j]) as f64).abs());
                    tr.push((luma(pan.truth[i]) as f64 - luma(pan.truth[j]) as f64).abs());
                }
            }
        }
        let ratio = st.seam_p95 / st.truth_seam_p95.max(1e-9);
        let off = st.ssr_off as f64 / (st.n as f64 / 2.0).max(1.0) * 100.0;
        println!(
            "  r{:.2} {:<14} {:>6.2}% | 命中桶 {:>5.2}% ({}) 兜底桶 {:>5.2}% ({}) | 界 {:>4.2}× | {} ms",
            rg, tag, st.err, st.err_hit, st.n_hit, st.err_fb, st.n_fb, ratio, st.ms as u64
        );
        let _ = (pct95, &br, &tr);
        csv.push_str(&format!(
            "{tag},{:.2},{:.2},{:.2},{:.2},{},{},{},{}\n",
            rg, st.err, st.err_hit, st.err_fb, ratio, st.n_hit, st.n_fb, st.ms as u64
        ));
    }
    }
    std::fs::write(out_dir.join("reshb.csv"), csv)?;
    println!("  已写 reshb.csv");
    Ok(())
}

fn q34_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::rough::ggx_reflect;
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::{project, trace_ssr_dir, SsrParams};

    const BW: usize = 160;
    const BH: usize = 120;
    const K: usize = 8;
    const ALB: f32 = 0.05;

    println!("===== 第三十四格：命中桶 3.67% 的来源拆解 =====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env_at = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env_at);

    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };

    let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
        let a = if prim == 0 && sg_of(q) > 0.0 {
            V3::new(ALB, ALB, ALB + 0.01)
        } else {
            s.prims[prim].albedo
        };
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env_at(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| V3::new(0.0, 0.0, 0.0));
    let prm = SsrParams::default();
    let pn = V3::new(0.0, 1.0, 0.0);
    let alpha_g = (0.10f32 * 0.10).max(1e-4);

    // 量化工具
    let qn = |n: V3, bits: u32| -> V3 {
        if bits >= 24 {
            return n;
        }
        let steps = ((1u32 << bits) - 1) as f32;
        let q = |x: f32| -> f32 {
            let u = (x * 0.5 + 0.5).clamp(0.0, 1.0);
            (u * steps).round() / steps * 2.0 - 1.0
        };
        V3::new(q(n.x), q(n.y), q(n.z)).normalize()
    };
    let qalb = |a: V3, bits: u32| -> V3 {
        let steps = ((1u32 << bits) - 1) as f32;
        let q = |x: f32| (x.clamp(0.0, 1.0) * steps).round() / steps;
        V3::new(q(a.x), q(a.y), q(a.z))
    };

    let mut csv = String::from("arm,desc,err_pct,ratio_to_base,n_hit\n");
    println!("  {:<22} {:>9} {:>8}", "变体", "同方向差", "相对基准");

    // 六个变体：基准 / 法线 8bit / 法线 10bit / albedo 8bit / 位置取像素中心 / 全部叠加
    let mut arms: Vec<(&str, u32, u32, bool, bool)> = vec![
        ("B 基准（精确）", 24, 24, false, false),
        ("法线 8bit", 8, 24, false, false),
        ("法线 10bit", 10, 24, false, false),
        ("albedo 8bit", 24, 8, false, false),
        ("位置=像素中心", 24, 24, true, false),
        ("全部量化", 8, 8, true, true),
    ];

    let mut base_err = 0.0f64;
    for (name, nbits, abits, pos_center, bilin) in arms.drain(..) {
        let (mut ss, mut ts, mut hitn) = (0.0f64, 1e-12f64, 0usize);
        let mut rng = Rng(0x3a17);
        for i in 0..BW * BH {
            if gi.prim[i] != 0 || gi.normal[i].dot(pn) < 0.9 {
                continue;
            }
            let p = gi.pos[i];
            let nn = gi.normal[i];
            let v = (p - cam.eye).normalize();
            let o = p + nn * 1e-4;
            let (mut sa_, mut st_) = (0.0f64, 0.0f64);
            let mut ok = 0usize;
            for _ in 0..K {
                let r = ggx_reflect(&mut rng, nn, v, alpha_g)
                    .unwrap_or_else(|| (v - nn * (2.0 * v.dot(nn))).normalize());
                let truth = match s.trace(o, r) {
                    Some(h) => shade(h.p, h.n, h.prim, &mut rng),
                    None => continue,
                };
                let h = match trace_ssr_dir(&cam, &gi, p, nn, r, &prm) {
                    Ok(h) => h,
                    Err(_) => continue,
                };
                let hp = gi.prim[h.idx];
                if hp >= s.prims.len() {
                    continue;
                }
                let mut sp = p + r * h.t;
                if pos_center {
                    // ��拟"命中点只到像素精度"：用该像素的主光线位置
                    sp = gi.pos[h.idx];
                }
                let mut hn = gi.normal[h.idx];
                if bilin {
                    // 用屏幕空间的亚像素坐标做 4 邻域双线性（模拟跨法线边重采样）
                    if let Some((fx, fy, _z)) = project(&cam, p + r * h.t) {
                        let ix = fx.floor() as isize;
                        let iy = fy.floor() as isize;
                        let tx = fx - ix as f32;
                        let ty = fy - iy as f32;
                        let mut acc = V3::new(0.0, 0.0, 0.0);
                        for (dx, dy, w) in [
                            (0isize, 0isize, (1.0 - tx) * (1.0 - ty)),
                            (1, 0, tx * (1.0 - ty)),
                            (0, 1, (1.0 - tx) * ty),
                            (1, 1, tx * ty),
                        ] {
                            let jx = ix + dx;
                            let jy = iy + dy;
                            if jx < 0 || jy < 0 || jx >= BW as isize || jy >= BH as isize {
                                acc = acc + hn * w;
                                continue;
                            }
                            let j = jy as usize * BW + jx as usize;
                            acc = acc + gi.normal[j] * w;
                        }
                        hn = acc.normalize();
                    }
                }
                hn = qn(hn, nbits);
                let a = if hp == 0 && sg_of(sp) > 0.0 {
                    V3::new(ALB, ALB, ALB + 0.01)
                } else {
                    s.prims[hp].albedo
                };
                let a = qalb(a, abits);
                let e = env_at(sp, hn);
                let b = h.color
                    + V3::new(
                        a.x / std::f32::consts::PI * e.x,
                        a.y / std::f32::consts::PI * e.y,
                        a.z / std::f32::consts::PI * e.z,
                    );
                sa_ += luma(b) as f64;
                st_ += luma(truth) as f64;
                ok += 1;
            }
            if ok == 0 {
                continue;
            }
            hitn += 1;
            ss += (sa_ - st_).abs();
            ts += st_;
        }
        let err = ss / ts * 100.0;
        if base_err == 0.0 {
            base_err = err;
        }
        println!(
            "  {:<22} {:>8.2}% {:>7.0}%",
            name, err, err / base_err * 100.0
        );
        csv.push_str(&format!(
            "{},{:.2},{:.0},{}\n",
            name, err, err / base_err * 100.0, hitn
        ));
    }
    // 对照：真值去掉间接项（只太阳+探针环境），看 B 臂离它多远
    {
        let (mut ss, mut ts) = (0.0f64, 1e-12f64);
        let mut rng = Rng(0x3a17);
        for i in 0..BW * BH {
            if gi.prim[i] != 0 || gi.normal[i].dot(pn) < 0.9 {
                continue;
            }
            let p = gi.pos[i];
            let nn = gi.normal[i];
            let v = (p - cam.eye).normalize();
            let o = p + nn * 1e-4;
            let (mut sa_, mut st_) = (0.0f64, 0.0f64);
            let mut ok = 0usize;
            for _ in 0..K {
                let r = ggx_reflect(&mut rng, nn, v, alpha_g)
                    .unwrap_or_else(|| (v - nn * (2.0 * v.dot(nn))).normalize());
                let truth = match s.trace(o, r) {
                    Some(h) => {
                        let a = if h.prim == 0 && sg_of(h.p) > 0.0 {
                            V3::new(ALB, ALB, ALB + 0.01)
                        } else {
                            s.prims[h.prim].albedo
                        };
                        let e = s.sun_irradiance(h.p, h.n, 1, &mut rng);
                        let ee = env_at(h.p, h.n);
                        V3::new(
                            a.x / std::f32::consts::PI * (e.x + ee.x),
                            a.y / std::f32::consts::PI * (e.y + ee.y),
                            a.z / std::f32::consts::PI * (e.z + ee.z),
                        )
                    }
                    None => continue,
                };
                let h = match trace_ssr_dir(&cam, &gi, p, nn, r, &prm) {
                    Ok(h) => h,
                    Err(_) => continue,
                };
                let hp = gi.prim[h.idx];
                if hp >= s.prims.len() {
                    continue;
                }
                let sp_ = p + r * h.t;
                let hn = gi.normal[h.idx];
                let a = if hp == 0 && sg_of(sp_) > 0.0 {
                    V3::new(ALB, ALB, ALB + 0.01)
                } else {
                    s.prims[hp].albedo
                };
                let e = env_at(sp_, hn);
                let b = h.color
                    + V3::new(
                        a.x / std::f32::consts::PI * e.x,
                        a.y / std::f32::consts::PI * e.y,
                        a.z / std::f32::consts::PI * e.z,
                    );
                sa_ += luma(b) as f64;
                st_ += luma(truth) as f64;
                ok += 1;
            }
            if ok == 0 {
                continue;
            }
            ss += (sa_ - st_).abs();
            ts += st_;
        }
        let err = ss / ts * 100.0;
        println!(
            "  {:<22} {:>8.2}% {:>7.0}%",
            "B vs 真值去间接",
            err,
            err / base_err * 100.0
        );
        csv.push_str(&format!("B vs truth-no-gather,{:.2},{:.0},0\n", err, err / base_err * 100.0));
    }

    // 第二组：同样是 B 臂（精确几何），但把**缓冲自己**渲得更准（太阳 8 spp / 间接 4）
    for (tag, mode, sp, gp) in [
        ("buf RadN(4)/1spp", 4usize, 1usize, 1u32),
        ("buf RadN(4)/8,4", 4, 8, 4),
    ] {
        let cam2 = base_camera(BW, BH);
        let gi2 = render_gi_env(&s, &cam2, GiMode::RadN(mode), sp, gp, &|_, _| V3::new(0.0, 0.0, 0.0));
        let (mut ss, mut ts, mut hitn) = (0.0f64, 1e-12f64, 0usize);
        let mut rng = Rng(0x3a17);
        for i in 0..BW * BH {
            if gi2.prim[i] != 0 || gi2.normal[i].dot(pn) < 0.9 {
                continue;
            }
            let p = gi2.pos[i];
            let nn = gi2.normal[i];
            let v = (p - cam2.eye).normalize();
            let o = p + nn * 1e-4;
            let (mut sa_, mut st_) = (0.0f64, 0.0f64);
            let mut ok = 0usize;
            for _ in 0..K {
                let r = ggx_reflect(&mut rng, nn, v, alpha_g)
                    .unwrap_or_else(|| (v - nn * (2.0 * v.dot(nn))).normalize());
                let truth = match s.trace(o, r) {
                    Some(h) => shade(h.p, h.n, h.prim, &mut rng),
                    None => continue,
                };
                let h = match trace_ssr_dir(&cam2, &gi2, p, nn, r, &prm) {
                    Ok(h) => h,
                    Err(_) => continue,
                };
                let hp = gi2.prim[h.idx];
                if hp >= s.prims.len() {
                    continue;
                }
                let sp_ = p + r * h.t;
                let hn = gi2.normal[h.idx];
                let a = if hp == 0 && sg_of(sp_) > 0.0 {
                    V3::new(ALB, ALB, ALB + 0.01)
                } else {
                    s.prims[hp].albedo
                };
                let e = env_at(sp_, hn);
                let b = h.color
                    + V3::new(
                        a.x / std::f32::consts::PI * e.x,
                        a.y / std::f32::consts::PI * e.y,
                        a.z / std::f32::consts::PI * e.z,
                    );
                sa_ += luma(b) as f64;
                st_ += luma(truth) as f64;
                ok += 1;
            }
            if ok == 0 {
                continue;
            }
            hitn += 1;
            ss += (sa_ - st_).abs();
            ts += st_;
        }
        let err = ss / ts * 100.0;
        println!(
            "  {:<22} {:>8.2}% {:>7.0}%  (命中 {} px)",
            tag,
            err,
            err / base_err * 100.0,
            hitn
        );
        csv.push_str(&format!("{},{:.2},{:.0},{}\n", tag, err, err / base_err * 100.0, hitn));
    }

    // 第三组：真值的太阳采样数（缓冲固定 8 spp），看"参照自己有多噪"
    for tsp in [1usize, 4, 8, 16, 32, 64] {
        let (mut ss, mut ts, mut hitn) = (0.0f64, 1e-12f64, 0usize);
        let mut rng = Rng(0x3a17);
        for i in 0..BW * BH {
            if gi.prim[i] != 0 || gi.normal[i].dot(pn) < 0.9 {
                continue;
            }
            let p = gi.pos[i];
            let nn = gi.normal[i];
            let v = (p - cam.eye).normalize();
            let o = p + nn * 1e-4;
            let (mut sa_, mut st_) = (0.0f64, 0.0f64);
            let mut ok = 0usize;
            for _ in 0..K {
                let r = ggx_reflect(&mut rng, nn, v, alpha_g)
                    .unwrap_or_else(|| (v - nn * (2.0 * v.dot(nn))).normalize());
                let truth = match s.trace(o, r) {
                    Some(h) => {
                        let a = if h.prim == 0 && sg_of(h.p) > 0.0 {
                            V3::new(ALB, ALB, ALB + 0.01)
                        } else {
                            s.prims[h.prim].albedo
                        };
                        let e = s.sun_irradiance(h.p, h.n, tsp, &mut rng);
                        let ee = env_at(h.p, h.n);
                        let ei = s.gather(h.p, h.n);
                        V3::new(
                            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
                            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
                            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
                        )
                    }
                    None => continue,
                };
                let h = match trace_ssr_dir(&cam, &gi, p, nn, r, &prm) {
                    Ok(h) => h,
                    Err(_) => continue,
                };
                let hp = gi.prim[h.idx];
                if hp >= s.prims.len() {
                    continue;
                }
                let sp_ = p + r * h.t;
                let hn = gi.normal[h.idx];
                let a = if hp == 0 && sg_of(sp_) > 0.0 {
                    V3::new(ALB, ALB, ALB + 0.01)
                } else {
                    s.prims[hp].albedo
                };
                let e = env_at(sp_, hn);
                let b = h.color
                    + V3::new(
                        a.x / std::f32::consts::PI * e.x,
                        a.y / std::f32::consts::PI * e.y,
                        a.z / std::f32::consts::PI * e.z,
                    );
                sa_ += luma(b) as f64;
                st_ += luma(truth) as f64;
                ok += 1;
            }
            if ok == 0 {
                continue;
            }
            hitn += 1;
            ss += (sa_ - st_).abs();
            ts += st_;
        }
        let err = ss / ts * 100.0;
        println!(
            "  {:<22} {:>8.2}% {:>7.0}%  ({} px)",
            format!("真值太阳 {tsp} spp"),
            err,
            err / base_err * 100.0,
            hitn
        );
        csv.push_str(&format!(
            "truth {tsp}spp,{:.2},{:.0},{}\n",
            err,
            err / base_err * 100.0,
            hitn
        ));
    }

    std::fs::write(out_dir.join("q34.csv"), csv)?;
    println!("  已写 q34.csv");
    Ok(())
}

fn q35_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::rough::ggx_reflect;
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::{trace_ssr_dir, SsrParams};

    const BW: usize = 160;
    const BH: usize = 120;
    const K: usize = 8;
    const ALB: f32 = 0.05;

    println!("===== 第三十五格：2.86% 拆解（求值点 / 插值 / 公式）=====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env_at = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env_at);

    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };

    let alb_of = |prim: usize, q: V3| -> V3 {
        if prim == 0 && sg_of(q) > 0.0 {
            V3::new(ALB, ALB, ALB + 0.01)
        } else {
            s.prims[prim].albedo
        }
    };
    let radiance = |q: V3, nq: V3, prim: usize, spp: usize, rng: &mut Rng| -> V3 {
        let a = alb_of(prim, q);
        let e = s.sun_irradiance(q, nq, spp, rng);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ei.z),
        )
    };
    let add_env = |c: V3, q: V3, nq: V3, prim: usize| -> V3 {
        let a = alb_of(prim, q);
        let ee = env_at(q, nq);
        c + V3::new(
            a.x / std::f32::consts::PI * ee.x,
            a.y / std::f32::consts::PI * ee.y,
            a.z / std::f32::consts::PI * ee.z,
        )
    };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1usize, 1u32, &|_, _| V3::new(0.0, 0.0, 0.0));
    let prm = SsrParams::default();
    let pn = V3::new(0.0, 1.0, 0.0);
    let alpha_g = (0.10f32 * 0.10).max(1e-4);

    let arms = [
        "B1 buf.color 双线性",
        "B2 buf.color 最近邻",
        "R1 精确点重算(太阳8)",
        "R2 像素中心重算(太阳8)",
        "R3 精确点重算(太阳64)",
    ];
    let mut csv = String::from("arm,err_pct,n_hit\n");
    println!("  {:<24} {:>9} {:>8}", "变体", "同方向差", "命中px");
    let mut first = true;
    let mut base_err = 1.0f64;
    for (ai, tag) in arms.iter().enumerate() {
        let (mut ss, mut ts, mut hitn) = (0.0f64, 1e-12f64, 0usize);
        let mut rng = Rng(0x3a17);
        for i in 0..BW * BH {
            if gi.prim[i] != 0 || gi.normal[i].dot(pn) < 0.9 {
                continue;
            }
            let p = gi.pos[i];
            let nn = gi.normal[i];
            let v = (p - cam.eye).normalize();
            let o = p + nn * 1e-4;
            let (mut sa_, mut st_) = (0.0f64, 0.0f64);
            let mut ok = 0usize;
            for _ in 0..K {
                let r = ggx_reflect(&mut rng, nn, v, alpha_g)
                    .unwrap_or_else(|| (v - nn * (2.0 * v.dot(nn))).normalize());
                let truth = match s.trace(o, r) {
                    Some(h) => {
                        let c = radiance(h.p, h.n, h.prim, 64, &mut rng);
                        add_env(c, h.p, h.n, h.prim)
                    }
                    None => continue,
                };
                let h = match trace_ssr_dir(&cam, &gi, p, nn, r, &prm) {
                    Ok(h) => h,
                    Err(_) => continue,
                };
                let hp = gi.prim[h.idx];
                if hp >= s.prims.len() {
                    continue;
                }
                let exact = p + r * h.t;
                let hn = gi.normal[h.idx];
                let value = match ai {
                    0 => add_env(h.color, exact, hn, hp),
                    1 => {
                        let c = gi.rgb[h.idx];
                        add_env(c, exact, hn, hp)
                    }
                    2 => {
                        let c = radiance(exact, hn, hp, 8, &mut rng);
                        add_env(c, exact, hn, hp)
                    }
                    3 => {
                        let c = radiance(gi.pos[h.idx], hn, hp, 8, &mut rng);
                        add_env(c, gi.pos[h.idx], hn, hp)
                    }
                    _ => {
                        let c = radiance(exact, hn, hp, 64, &mut rng);
                        add_env(c, exact, hn, hp)
                    }
                };
                sa_ += luma(value) as f64;
                st_ += luma(truth) as f64;
                ok += 1;
            }
            if ok == 0 {
                continue;
            }
            hitn += 1;
            ss += (sa_ - st_).abs();
            ts += st_;
        }
        let err = ss / ts * 100.0;
        if first {
            base_err = err;
            first = false;
        }
        println!("  {:<24} {:>8.2}% {:>8}", tag, err, hitn);
        csv.push_str(&format!("{tag},{:.2},{}\n", err, hitn));
    }
    let _ = base_err;
    std::fs::write(out_dir.join("q35.csv"), csv)?;
    println!("  已写 q35.csv");
    Ok(())
}

fn q36_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::rough::ggx_reflect;
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::hybrid::{MixParams, measure_rough_mix_alb_env};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const TK: usize = 16;
    const ALB: f32 = 0.05;

    println!("===== 第三十六格：整项重算上屏（端到端）=====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base
        .prims
        .iter()
        .map(|q| Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);

    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };

    let mut shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
        let a = if prim == 0 && sg_of(q) > 0.0 {
            V3::new(ALB, ALB, ALB + 0.01)
        } else {
            s.prims[prim].albedo
        };
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1usize, 1u32, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pc = V3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let pn = V3::new(0.0, 1.0, 0.0);
    let prm = SsrParams::default();
    let (cube2, _pst) = capture_gi(&s, pc, 64, &mut shade);
    let (pv, _pms, _sk) = planar_view_flip(&cam, &s, V3::new(0.0, 0.0, 0.0), pn, &mut shade, 2);

    let mut alb_map = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        alb_map[i] = if sg_of(gi.pos[i]) > 0.0 {
            ALB
        } else {
            luma(s.prims[0].albedo)
        };
    }

    let mut csv = String::from("arm,rough,err_pct,err_hit,err_fb,ratio_boundary,n_hit,n_fb,ms\n");
    println!("  {:<20} {:>7} {:>8} {:>9} {:>8} {:>7}", "臂", "误差", "命中桶", "兜底桶", "界残差", "ms");

    for &rg in &[0.10f32, 0.40] {
        for (tag, mode) in [("A 不重着色", 0u8), ("B 只补环境", 1), ("C 整项重算", 2)] {
            let map = vec![rg; BW * BH];
            let mut m = MixParams::default();
            m.rough = rg;
            m.cone = 8;
            m.feather_px = 1.0;
            m.truth_cone = TK;
            m.sky_if_up = true;
            m.joint_w = true;
            m.reshade = mode > 0;
            m.full_shade = mode == 2;
            let mut pan = MirrorPanels::new(BW, BH);
            let mut sh = shade;
            let st = measure_rough_mix_alb_env(
                &cam, &s, &gi, &cube2, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
                Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
            );
            let ratio = st.seam_p95 / st.truth_seam_p95.max(1e-9);
            println!(
                "  {:<20} {:>6.2} {:>7.2}% {:>8.2}% {:>8.2} {:>6.0}",
                tag, st.err * 100.0, st.err_hit * 100.0, st.err_fb * 100.0, ratio, st.ms
            );
            csv.push_str(&format!(
                "{tag},{rg},{:.2},{:.2},{:.2},{:.2},{},{},{}\n",
                st.err * 100.0,
                st.err_hit * 100.0,
                st.err_fb * 100.0,
                ratio,
                st.n_hit,
                st.n_fb,
                st.ms
            ));
        }
    }
    std::fs::write(out_dir.join("q36.csv"), csv)?;
    println!("  已写 q36.csv");
    Ok(())
}

fn q37_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_alb_env, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const TK: usize = 16;
    const ALB: f32 = 0.05;

    println!("===== 第三十七格：兜底桶 1.34% 到底是谁 =====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base.prims.iter().map(|q| Aabb { bmin: q.bmin, bmax: q.bmax }).collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);

    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };

    let shade_n = |q: V3, nq: V3, prim: usize, spp: usize, rng: &mut Rng| -> V3 {
        let a = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, spp, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1usize, 1u32, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pc = V3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let pn = V3::new(0.0, 1.0, 0.0);
    let prm = SsrParams::default();

    let mut alb_map = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        alb_map[i] = if sg_of(gi.pos[i]) > 0.0 { ALB } else { luma(s.prims[0].albedo) };
    }
    let mk_cube = |res: usize| -> depth_contract::ibl::Cube {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade_n(q, n, pr, 1, rng);
        let (c, _st) = capture_gi(&s, pc, res, &mut sh);
        c
    };
    let mk_pv = |spp: usize| -> Vec<V3> {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade_n(q, n, pr, spp, rng);
        let (pv, _a, _b) = planar_view_flip(&cam, &s, V3::new(0.0, 0.0, 0.0), pn, &mut sh, 2);
        pv
    };

    let mut csv = String::from("arm,desc,err_pct,err_hit,err_fb,n_fb,ms\n");
    println!("  {:<24} {:>8} {:>9} {:>8}", "变体", "总量", "兜底桶", "兜底px");

    // mode: 0=joint  1=纯平面  2=纯探针(天空)  3=纯探针(cube)
    let arms: [(&str, &str, u8, usize); 6] = [
        ("A 基准 joint", "现状，pv 1spp", 0, 1),
        ("B 纯平面 1spp", "planar_w=1", 1, 1),
        ("C 纯平面 8spp", "pv 太阳 8 spp", 1, 8),
        ("D 纯平面 64spp", "pv 太阳 64 spp", 1, 64),
        ("E 纯探针 天空", "planar_w=0 + sky_if_up", 2, 1),
        ("F 纯探针 cube", "planar_w=0，全 cube", 3, 1),
    ];
    for (tag, desc, mode, pv_spp) in arms {
        let cube = mk_cube(64);
        let pv = mk_pv(pv_spp);
        let map = vec![0.10f32; BW * BH];
        let mut m = MixParams::default();
        m.rough = 0.10;
        m.cone = 8;
        m.feather_px = 1.0;
        m.truth_cone = TK;
        m.sky_if_up = mode == 2;
        m.reshade = false;
        match mode {
            0 => m.joint_w = true,
            1 => m.planar_w = 1.0,
            _ => m.planar_w = 0.0,
        }
        let mut pan = MirrorPanels::new(BW, BH);
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade_n(q, n, pr, 1, rng);
        let st = measure_rough_mix_alb_env(
            &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
            Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
        );
        println!("  {:<24} {:>7.2}% {:>8.2}% {:>8}", tag, st.err, st.err_fb, st.n_fb);
        csv.push_str(&format!(
            "{tag},\"{desc}\",{:.2},{:.2},{:.2},{},{:.1}\n",
            st.err, st.err_hit, st.err_fb, st.n_fb, st.ms
        ));
    }

    // ---- 锥宽扫描：平面视图的误差是否随粗糙度（锥宽）涨 ----
    println!("  -- 纯平面视图 vs 锥宽 --");
    for &rg in &[0.02f32, 0.05, 0.10, 0.20] {
        let cube = mk_cube(64);
        let pv = mk_pv(1);
        let map = vec![rg; BW * BH];
        let mut m = MixParams::default();
        m.rough = rg;
        m.cone = 8;
        m.feather_px = 1.0;
        m.truth_cone = TK;
        m.planar_w = 1.0;
        m.sky_if_up = false;
        let mut pan = MirrorPanels::new(BW, BH);
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade_n(q, n, pr, 1, rng);
        let st = measure_rough_mix_alb_env(
            &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
            Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
        );
        println!("  rough {:.2}  兜底桶 {:>6.2}%  总 {:>6.2}%", rg, st.err_fb, st.err);
        csv.push_str(&format!(
            "PV rough{rg:.2},\"平面视图 锥宽扫描\",{:.2},{:.2},{:.2},{},{:.1}\n",
            st.err, st.err_hit, st.err_fb, st.n_fb, st.ms
        ));
    }

    std::fs::write(out_dir.join("q37.csv"), csv)?;
    println!("  已写 q37.csv");
    Ok(())
}

fn blur_img(src: &[depth_contract::math::Vec3], w: usize, h: usize, sigma: f32) -> Vec<depth_contract::math::Vec3> {
    use depth_contract::math::Vec3;
    if sigma < 0.3 {
        return src.to_vec();
    }
    let r = (sigma * 3.0).ceil() as isize;
    let mut k = Vec::new();
    let mut ks = 0.0f32;
    for i in -r..=r {
        let x = i as f32;
        let v = (-0.5 * (x / sigma) * (x / sigma)).exp();
        k.push(v);
        ks += v;
    }
    for v in k.iter_mut() {
        *v /= ks;
    }
    let mut tmp = vec![Vec3::new(0.0, 0.0, 0.0); w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = Vec3::new(0.0, 0.0, 0.0);
            for (ki, i) in (-r..=r).enumerate() {
                let xx = ((x as isize + i).clamp(0, w as isize - 1)) as usize;
                acc = acc + src[y * w + xx] * k[ki];
            }
            tmp[y * w + x] = acc;
        }
    }
    let mut out = vec![Vec3::new(0.0, 0.0, 0.0); w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = Vec3::new(0.0, 0.0, 0.0);
            for (ki, i) in (-r..=r).enumerate() {
                let yy = ((y as isize + i).clamp(0, h as isize - 1)) as usize;
                acc = acc + tmp[yy * w + x] * k[ki];
            }
            out[y * w + x] = acc;
        }
    }
    out
}

fn q38_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_alb_env, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const TK: usize = 16;
    const ALB: f32 = 0.05;

    println!("===== 第三十八格：按锥宽预滤波平面视图 =====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base.prims.iter().map(|q| Aabb { bmin: q.bmin, bmax: q.bmax }).collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };
    let shade_n = |q: V3, nq: V3, prim: usize, spp: usize, rng: &mut Rng| -> V3 {
        let a = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, spp, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };
    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1usize, 1u32, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pc = V3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let pn = V3::new(0.0, 1.0, 0.0);
    let prm = SsrParams::default();
    let (cube, _st) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade_n(q, n, pr, 1, rng);
        capture_gi(&s, pc, 64, &mut sh)
    };
    let (pv0, _a, _b) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade_n(q, n, pr, 1, rng);
        planar_view_flip(&cam, &s, V3::new(0.0, 0.0, 0.0), pn, &mut sh, 2)
    };
    let mut alb_map = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        alb_map[i] = if sg_of(gi.pos[i]) > 0.0 { ALB } else { luma(s.prims[0].albedo) };
    }

    let mut csv = String::from("rough,gain_px,sigma_px,err_pct,err_hit,err_fb,n_fb,ms\n");
    println!("  {:<6} {:>9} {:>9} {:>9} {:>8}", "rough", "sigma", "总量", "兜底桶", "耗时");
    for &rg in &[0.02f32, 0.05, 0.10, 0.20, 0.35] {
        for &gain in &[0.0f32, 20.0, 40.0, 80.0] {
            let sigma = rg * gain;
            let pv = blur_img(&pv0, BW, BH, sigma);
            let map = vec![rg; BW * BH];
            let mut m = MixParams::default();
            m.rough = rg;
            m.cone = 8;
            m.feather_px = 1.0;
            m.truth_cone = TK;
            m.planar_w = 1.0;
            m.sky_if_up = false;
            let mut pan = MirrorPanels::new(BW, BH);
            let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade_n(q, n, pr, 1, rng);
            let st = measure_rough_mix_alb_env(
                &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
                Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
            );
            println!(
                "  {:<6.2} {:>8.1} {:>8.2}% {:>8.2}% {:>7.0}",
                rg, sigma, st.err, st.err_fb, st.ms
            );
            csv.push_str(&format!(
                "{rg:.2},{gain:.0},{sigma:.2},{:.2},{:.2},{:.2},{},{:.1}\n",
                st.err, st.err_hit, st.err_fb, st.n_fb, st.ms
            ));
        }
    }
    std::fs::write(out_dir.join("q38.csv"), csv)?;
    println!("  已写 q38.csv");
    Ok(())
}

fn q39_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{planar_view_flip, MirrorPanels};
    use depth_contract::rough::ggx_reflect;
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::{trace_ssr_dir, SsrParams};

    const BW: usize = 160;
    const BH: usize = 120;
    const TK: usize = 16;
    const ALB: f32 = 0.05;

    println!("===== 第三十九格：兜底桶的比值诊断 =====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base.prims.iter().map(|q| Aabb { bmin: q.bmin, bmax: q.bmax }).collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
        let a = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };
    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1usize, 1u32, &|_, _| V3::new(0.0, 0.0, 0.0));
    let (pv0, _a, _b) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        planar_view_flip(&cam, &s, V3::new(0.0, 0.0, 0.0), V3::new(0.0, 1.0, 0.0), &mut sh, 2)
    };
    let prm = SsrParams::default();
    let pn = V3::new(0.0, 1.0, 0.0);

    let mut csv = String::from("rough,item,value\n");
    println!("  {:<18} {:>9} {:>9} {:>9}", "项", "p10", "p50", "p90");

    for &rg in &[0.10f32, 0.20, 0.35] {
        let alpha = (rg * rg).max(1e-4);
        let mut ratios = Vec::new();
        let mut abss = 0.0f64;
        let mut tots = 0.0f64;
        let mut blocks = vec![(0.0f64, 1e-12f64); 16];
        let mut rng = Rng(0x77c1);
        for i in 0..BW * BH {
            if gi.prim[i] != 0 || gi.normal[i].dot(pn) < 0.9 {
                continue;
            }
            let p = gi.pos[i];
            let nn = gi.normal[i];
            let v = (p - cam.eye).normalize();
            let o = p + nn * 1e-4;
            let mut ts = 0.0f64;
            let mut miss = 0usize;
            for _ in 0..TK {
                let r = ggx_reflect(&mut rng, nn, v, alpha)
                    .unwrap_or_else(|| (v - nn * (2.0 * v.dot(nn))).normalize());
                let t = match s.trace(o, r) {
                    Some(h) => shade(h.p, h.n, h.prim, &mut rng),
                    None => s.sky,
                };
                ts += luma(t) as f64;
                if trace_ssr_dir(&cam, &gi, p, nn, r, &prm).is_err() {
                    miss += 1;
                }
            }
            let truth = ts / TK as f64;
            if truth < 1e-6 || miss == 0 {
                continue;
            }
            let pv = luma(pv0[i]) as f64;
            ratios.push(pv / truth);
            abss += (pv - truth).abs();
            tots += truth;
            let bi = ((i / BW) / 30) * 4 + ((i % BW) / 40);
            blocks[bi].0 += (pv - truth).abs();
            blocks[bi].1 += truth;
        }
        ratios.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let q = |f: f64| ratios[((ratios.len() - 1) as f64 * f).round() as usize];
        println!(
            "  rough {:<4.2}     ratio p10 {:>6.3} p50 {:>6.3} p90 {:>6.3}  均值 {:>6.3}",
            rg,
            q(0.10),
            q(0.50),
            q(0.90),
            ratios.iter().sum::<f64>() / ratios.len() as f64
        );
        println!("      误差 {:.2}%   pv<truth 占 {:.1}%", abss / tots * 100.0,
            ratios.iter().filter(|v| **v < 1.0).count() as f64 / ratios.len() as f64 * 100.0);
        let mut blk = String::new();
        for (bi, (a, t)) in blocks.iter().enumerate() {
            blk.push_str(&format!("{:>5.1}", if *t > 1e-9 { a / t * 100.0 } else { 0.0 }));
            if bi % 4 == 3 { blk.push_str("  |"); }
        }
        println!("      分块误差(4x4,%) {blk}");
        csv.push_str(&format!("{rg:.2},ratio_p10,{:.3}\n", q(0.10)));
        csv.push_str(&format!("{rg:.2},ratio_p50,{:.3}\n", q(0.50)));
        csv.push_str(&format!("{rg:.2},ratio_p90,{:.3}\n", q(0.90)));
        csv.push_str(&format!("{rg:.2},ratio_mean,{:.3}\n", ratios.iter().sum::<f64>() / ratios.len() as f64));
        csv.push_str(&format!("{rg:.2},frac_below,{:.3}\n",
            ratios.iter().filter(|v| **v < 1.0).count() as f64 / ratios.len() as f64));
        csv.push_str(&format!("{rg:.2},err_pct,{:.2}\n", abss / tots * 100.0));

    }
    std::fs::write(out_dir.join("q39.csv"), csv)?;
    println!("  已写 q39.csv");
    Ok(())
}

fn q40_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::planar_view_flip;
    use depth_contract::rough::ggx_reflect;
    use depth_contract::scene::{base_camera, Scene};

    const BW: usize = 160;
    const BH: usize = 120;
    const TK: usize = 16;

    println!("===== 第四十格：块状误差撞在什么几何上 =====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base.prims.iter().map(|q| Aabb { bmin: q.bmin, bmax: q.bmax }).collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
        let a = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };
    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1usize, 1u32, &|_, _| V3::new(0.0, 0.0, 0.0));
    let (pv0, _a, _b) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        planar_view_flip(&cam, &s, V3::new(0.0, 0.0, 0.0), V3::new(0.0, 1.0, 0.0), &mut sh, 2)
    };
    let pn = V3::new(0.0, 1.0, 0.0);

    // 类名：0 地面 / 1 方块 / 2 墙 / 3 天空
    let names = ["地面", "方块", "墙", "天空"];
    let mut csv = String::from("cls,grazing,n_px,err_pct\n");
    println!("  {:<8} {:>8} {:>8} {:>9} {:>8}", "命中", "掠射", "像素", "误差", "占比");
    for &rg in &[0.10f32, 0.20] {
        let alpha = (rg * rg).max(1e-4);
        let mut acc = vec![(0.0f64, 1e-12f64, 0usize); 8]; // cls*2 + grazing
        let mut rng = Rng(0x31a9);
        for i in 0..BW * BH {
            if gi.prim[i] != 0 || gi.normal[i].dot(pn) < 0.9 {
                continue;
            }
            let p = gi.pos[i];
            let nn = gi.normal[i];
            let v = (p - cam.eye).normalize();
            let o = p + nn * 1e-4;
            // 参考射线 = 镜面方向，决定该像素的几何类别
            let r0 = (v - nn * (2.0 * v.dot(nn))).normalize();
            let cls = match s.trace(o, r0) {
                Some(h) if h.prim <= 2 => h.prim,
                _ => 3,
            };
            let grazing = if r0.y.abs() < 0.25 { 1usize } else { 0usize };
            let mut ts = 0.0f64;
            for _ in 0..TK {
                let r = ggx_reflect(&mut rng, nn, v, alpha)
                    .unwrap_or_else(|| (v - nn * (2.0 * v.dot(nn))).normalize());
                let t = match s.trace(o, r) {
                    Some(h) => shade(h.p, h.n, h.prim, &mut rng),
                    None => s.sky,
                };
                ts += luma(t) as f64;
            }
            let truth = ts / TK as f64;
            if truth < 1e-6 {
                continue;
            }
            let pv = luma(pv0[i]) as f64;
            let e = acc[cls * 2 + grazing];
            acc[cls * 2 + grazing] = (e.0 + (pv - truth).abs(), e.1 + truth, e.2 + 1);
        }
        println!("  -- rough {rg:.2} --");
        let mut tot = (0.0f64, 1e-12f64);
        for c in 0..4 {
            for g in 0..2 {
                let a = acc[c * 2 + g];
                tot = (tot.0 + a.0, tot.1 + a.1);
                if a.2 == 0 {
                    continue;
                }
                println!(
                    "  {:<8} {:>8} {:>8} {:>8.2}% {:>7.1}%",
                    names[c],
                    if g == 1 { "是" } else { "否" },
                    a.2,
                    a.0 / a.1 * 100.0,
                    a.0 / 1e-12
                );
                csv.push_str(&format!(
                    "{rg:.2}-{}-g{g},{},{:.2}\n",
                    names[c], a.2, a.0 / a.1 * 100.0
                ));
            }
        }
        println!("  合计误差 {:.2}%", tot.0 / tot.1 * 100.0);
    }
    std::fs::write(out_dir.join("q40.csv"), csv)?;
    println!("  已写 q40.csv");
    Ok(())
}

fn q41_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_alb_env, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const TK: usize = 16;
    const ALB: f32 = 0.05;

    println!("===== 第四十一格：掠射天空项 =====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base.prims.iter().map(|q| Aabb { bmin: q.bmin, bmax: q.bmax }).collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };
    let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
        let a = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };
    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1usize, 1u32, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pc = V3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let pn = V3::new(0.0, 1.0, 0.0);
    let prm = SsrParams::default();
    let (cube, _st) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        capture_gi(&s, pc, 64, &mut sh)
    };
    let (pv, _a, _b) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        planar_view_flip(&cam, &s, V3::new(0.0, 0.0, 0.0), pn, &mut sh, 2)
    };
    let mut alb_map = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        alb_map[i] = if sg_of(gi.pos[i]) > 0.0 { ALB } else { luma(s.prims[0].albedo) };
    }

    let mut csv = String::from("rough,src,mix,err_pct,err_fb,ms\n");
    println!("  {:<8} {:>6} {:>8} {:>9} {:>7}", "源", "mix", "总量", "兜底桶", "ms");
    for &rg in &[0.10f32, 0.20] {
        for (src, envsrc) in [("关", false), ("cube", false), ("env", true)] {
            for &gm in &[0.0f32, 0.3, 0.6, 1.0] {
                if src == "关" && gm > 0.0 {
                    continue;
                }
                let map = vec![rg; BW * BH];
                let mut m = MixParams::default();
                m.rough = rg;
                m.cone = 8;
                m.feather_px = 1.0;
                m.truth_cone = TK;
                m.planar_w = 1.0;
                m.sky_if_up = true;
                m.graze_mix = gm;
                m.graze_env = envsrc;
                let mut pan = MirrorPanels::new(BW, BH);
                let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
                let st = measure_rough_mix_alb_env(
                    &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
                    Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
                );
                println!(
                    "  {:<8} {:>6.2} {:>7.2}% {:>8.2}% {:>6.0}",
                    src, gm, st.err, st.err_fb, st.ms
                );
                csv.push_str(&format!(
                    "{rg:.2},{src},{gm:.2},{:.2},{:.2},{:.1}\n",
                    st.err, st.err_fb, st.ms
                ));
            }
        }
    }
    std::fs::write(out_dir.join("q41.csv"), csv)?;
    println!("  已写 q41.csv");
    Ok(())
}

fn q42_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::rough::ggx_reflect;
    use depth_contract::scene::{base_camera, Scene};

    const BW: usize = 160;
    const BH: usize = 120;
    const REF: usize = 16;

    println!("===== 第四十二格：多方向兜底 N=1/2/4/8 =====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base.prims.iter().map(|q| Aabb { bmin: q.bmin, bmax: q.bmax }).collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
        let a = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };
    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1usize, 1u32, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pn = V3::new(0.0, 1.0, 0.0);

    let mut csv = String::from("rough,n,err_pct,rays_ms\n");
    println!("  {:<6} {:>4} {:>9} {:>10}", "rough", "N", "误差", "追线ms");
    for &rg in &[0.10f32, 0.20] {
        let alpha = (rg * rg).max(1e-4);
        for &n in &[1usize, 2, 4, 8] {
            let mut ss = 0.0f64;
            let mut tt = 1e-12f64;
            let mut rays = 0usize;
            let t0 = std::time::Instant::now();
            let mut rng = Rng(0x5d21);
            for i in 0..BW * BH {
                if gi.prim[i] != 0 || gi.normal[i].dot(pn) < 0.9 {
                    continue;
                }
                let p = gi.pos[i];
                let nn = gi.normal[i];
                let v = (p - cam.eye).normalize();
                let o = p + nn * 1e-4;
                let mut rs = 0.0f64;
                for _ in 0..REF {
                    let r = ggx_reflect(&mut rng, nn, v, alpha)
                        .unwrap_or_else(|| (v - nn * (2.0 * v.dot(nn))).normalize());
                    let c = match s.trace(o, r) {
                        Some(h) => shade(h.p, h.n, h.prim, &mut rng),
                        None => s.sky,
                    };
                    rs += luma(c) as f64;
                }
                let truth = rs / REF as f64;
                if truth < 1e-6 {
                    continue;
                }
                let mut asum = 0.0f64;
                for _ in 0..n {
                    let r = ggx_reflect(&mut rng, nn, v, alpha)
                        .unwrap_or_else(|| (v - nn * (2.0 * v.dot(nn))).normalize());
                    let c = match s.trace(o, r) {
                        Some(h) => shade(h.p, h.n, h.prim, &mut rng),
                        None => s.sky,
                    };
                    asum += luma(c) as f64;
                    rays += 1;
                }
                ss += (asum / n as f64 - truth).abs();
                tt += truth;
            }
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            println!("  {:<6.2} {:>4} {:>8.2}% {:>9.0}", rg, n, ss / tt * 100.0, ms);
            csv.push_str(&format!("{rg:.2},{n},{:.2},{:.0}\n", ss / tt * 100.0, ms));
        }
    }
    std::fs::write(out_dir.join("q42.csv"), csv)?;
    println!("  已写 q42.csv");
    Ok(())
}

fn q43_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_alb_env, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const TK: usize = 16;
    const ALB: f32 = 0.05;

    println!("===== 第四十三格：按粗糙度切换兜底（端到端）=====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base.prims.iter().map(|q| Aabb { bmin: q.bmin, bmax: q.bmax }).collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };
    let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
        let a = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };
    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1usize, 1u32, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pc = V3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let pn = V3::new(0.0, 1.0, 0.0);
    let prm = SsrParams::default();
    let (cube, _st) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        capture_gi(&s, pc, 64, &mut sh)
    };
    let (pv, _a, _b) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        planar_view_flip(&cam, &s, V3::new(0.0, 0.0, 0.0), pn, &mut sh, 2)
    };
    let mut alb_map = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        alb_map[i] = if sg_of(gi.pos[i]) > 0.0 { ALB } else { luma(s.prims[0].albedo) };
    }

    let mut csv = String::from("rough,fbn,err_pct,err_hit,err_fb,ms\n");
    println!("  {:<6} {:>4} {:>8} {:>9} {:>8} {:>6}", "rough", "N", "总量", "命中桶", "兜底桶", "ms");
    for &rg in &[0.10f32, 0.20, 0.35] {
        for &fbn in &[0usize, 8] {
            let map = vec![rg; BW * BH];
            let mut m = MixParams::default();
            m.rough = rg;
            m.cone = 8;
            m.feather_px = 1.0;
            m.truth_cone = TK;
            m.joint_w = true;
            m.fb_n = fbn;
            let mut pan = MirrorPanels::new(BW, BH);
            let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
            let st = measure_rough_mix_alb_env(
                &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
                Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
            );
            println!(
                "  {:<6.2} {:>4} {:>7.2}% {:>8.2}% {:>7.2}% {:>6.0}",
                rg, fbn, st.err, st.err_hit, st.err_fb, st.ms
            );
            csv.push_str(&format!(
                "{rg:.2},{fbn},{:.2},{:.2},{:.2},{:.0}\n",
                st.err, st.err_hit, st.err_fb, st.ms
            ));
        }
    }
    std::fs::write(out_dir.join("q43.csv"), csv)?;
    println!("  已写 q43.csv");
    Ok(())
}

fn q44_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_alb_env, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const TK: usize = 64;
    const ALB: f32 = 0.05;

    println!("===== 第四十四格：12.57% 是偏置还是噪声（分层采样）=====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base.prims.iter().map(|q| Aabb { bmin: q.bmin, bmax: q.bmax }).collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };
    let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
        let a = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };
    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1usize, 1u32, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pc = V3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let pn = V3::new(0.0, 1.0, 0.0);
    let prm = SsrParams::default();
    let (cube, _st) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        capture_gi(&s, pc, 64, &mut sh)
    };
    let (pv, _a, _b) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        planar_view_flip(&cam, &s, V3::new(0.0, 0.0, 0.0), pn, &mut sh, 2)
    };
    let mut alb_map = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        alb_map[i] = if sg_of(gi.pos[i]) > 0.0 { ALB } else { luma(s.prims[0].albedo) };
    }

    let mut csv = String::from("rough,arm,fbn,strat,seed,err_pct,err_hit,err_fb,ms\n");
    println!(
        "  {:<6} {:<6} {:>4} {:>5} {:>8} {:>9} {:>8} {:>6}",
        "rough", "arm", "N", "分层", "总量", "命中桶", "兜底桶", "ms"
    );
    // (rough, 名字, N, 分层, 种子)
    const S0: u32 = 0x20a7;
    let arms: [(f32, &str, usize, bool, u32); 23] = [
        (0.10, "r8", 8, false, S0),
        (0.10, "s8", 8, true, S0),
        (0.10, "s16", 16, true, S0),
        (0.20, "probe", 0, false, S0),
        (0.20, "r8", 8, false, S0),
        (0.20, "s4", 4, true, S0),
        (0.20, "s8", 8, true, S0),
        (0.20, "r16", 16, false, S0),
        (0.20, "s16", 16, true, S0),
        (0.20, "r32", 32, false, S0),
        (0.20, "r64", 64, false, S0),
        (0.20, "r8b", 8, false, 0x1234),
        (0.20, "r8c", 8, false, 0xbeef),
        (0.20, "r8d", 8, false, 0x7777),
        (0.20, "s8b", 8, true, 0x1234),
        (0.20, "s8c", 8, true, 0xbeef),
        (0.20, "s8d", 8, true, 0x7777),
        (0.35, "probe", 0, false, S0),
        (0.35, "r8", 8, false, S0),
        (0.35, "r16", 16, false, S0),
        (0.35, "s4", 4, true, S0),
        (0.35, "s8", 8, true, S0),
        (0.35, "s16", 16, true, S0),
    ];
    for &(rg, name, fbn, strat, sd) in arms.iter() {
        let map = vec![rg; BW * BH];
        let mut m = MixParams::default();
        m.rough = rg;
        m.cone = 8;
        m.feather_px = 1.0;
        m.truth_cone = TK;
        m.joint_w = true;
        m.fb_n = fbn;
        m.fb_strat = strat;
        m.seed = sd;
        // rough < 0.15 时 joint_w 把 planar 权重打到 1，第 43 格的 fb_switch 会让多方向完全不触发；
        // 这一格要把 .10 的多方向真的打开，所以阈值降到 0（并单独标注）。
        m.fb_switch = if rg < 0.15 { 0.0 } else { 0.15 };
        let mut pan = MirrorPanels::new(BW, BH);
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        let st = measure_rough_mix_alb_env(
            &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
            Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
        );
        println!(
            "  {:<6.2} {:<6} {:>4} {:>5} {:>7.2}% {:>8.2}% {:>7.2}% {:>6.0}",
            rg, name, fbn, if strat { "是" } else { "否" }, st.err, st.err_hit, st.err_fb, st.ms
        );
        csv.push_str(&format!(
            "{rg:.2},{name},{fbn},{},{sd:#x},{:.2},{:.2},{:.2},{:.0}\n",
            if strat { 1 } else { 0 },
            st.err, st.err_hit, st.err_fb, st.ms
        ));
    }
    // ---- 真值采样数扫描：误差里有多少是"真值自己没收敛" ----
    println!("  -- 真值采样数扫描（rough .20 / 随机 8 条） --");
    println!("  {:<8} {:>8} {:>9} {:>8}", "truthTK", "总量", "命中桶", "兜底桶");
    for &tk in &[16usize, 64, 256] {
        let map = vec![0.20f32; BW * BH];
        let mut m = MixParams::default();
        m.rough = 0.20;
        m.cone = 8;
        m.feather_px = 1.0;
        m.truth_cone = tk;
        m.joint_w = true;
        m.fb_n = 8;
        m.fb_strat = false;
        m.fb_switch = 0.15;
        let mut pan = MirrorPanels::new(BW, BH);
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        let st = measure_rough_mix_alb_env(
            &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
            Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
        );
        println!("  {:<8} {:>7.2}% {:>8.2}% {:>7.2}%", tk, st.err, st.err_hit, st.err_fb);
    }

    // ---- 射线覆盖检查：同一条 GGX 锥，随机 8 条 vs 分层 8 条 ----
    {
        use depth_contract::hybrid::ggx_reflect_strat;
        println!("  -- 8 条射线的张角覆盖（正入射，alpha=rough²） --");
        println!(
            "  {:<6} {:<6} {:>9} {:>9} {:>9} {:>11}",
            "rough", "采样", "均值角", "p50角", "p95角", "最宽射线p50"
        );
        for &rg in &[0.20f32, 0.35] {
            let alpha = (rg * rg).max(1e-4);
            for &strat in &[false, true] {
                let mut rng = Rng(0x20a7u32);
                let nn = V3::new(0.0, 1.0, 0.0);
                let v0 = V3::new(0.0, 1.0, 0.0);
                let mut angs: Vec<f32> = Vec::new();
                let mut maxs: Vec<f32> = Vec::new();
                for _ in 0..400 {
                    let mut mx = 0.0f32;
                    for kk in 0..8usize {
                        let rr = if strat {
                            ggx_reflect_strat(&mut rng, nn, v0, alpha, kk, 8)
                        } else {
                            depth_contract::rough::ggx_reflect(&mut rng, nn, v0, alpha)
                        }
                        .unwrap_or(V3::new(0.0, -1.0, 0.0));
                        let a = (-rr.y).clamp(-1.0, 1.0).acos().to_degrees();
                        angs.push(a);
                        if a > mx {
                            mx = a;
                        }
                    }
                    maxs.push(mx);
                }
                let mean = angs.iter().sum::<f32>() / angs.len() as f32;
                let pp = |qs: &Vec<f32>, q: f32| qs[((qs.len() - 1) as f32 * q) as usize];
                angs.sort_by(|a, b| a.partial_cmp(b).unwrap());
                maxs.sort_by(|a, b| a.partial_cmp(b).unwrap());
                println!(
                    "  {:<6.2} {:<6} {:>8.2}° {:>8.2}° {:>8.2}° {:>10.2}°",
                    rg,
                    if strat { "分层" } else { "随机" },
                    mean,
                    pp(&angs, 0.5),
                    pp(&angs, 0.95),
                    pp(&maxs, 0.5)
                );
            }
        }
    }

    std::fs::write(out_dir.join("q44.csv"), csv)?;
    println!("  已写 q44.csv");
    Ok(())
}

fn q45_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{ggx_reject_stats, measure_rough_mix_alb_env, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const TK: usize = 64;
    const ALB: f32 = 0.05;

    println!("===== 第四十五格：拒绝采样还是覆盖（随机臂 10.7% 的最后一次归因）=====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base.prims.iter().map(|q| Aabb { bmin: q.bmin, bmax: q.bmax }).collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };
    let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
        let a = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };
    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1usize, 1u32, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pc = V3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let pn = V3::new(0.0, 1.0, 0.0);
    let prm = SsrParams::default();
    let (cube, _st) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        capture_gi(&s, pc, 64, &mut sh)
    };
    let (pv, _a, _b) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        planar_view_flip(&cam, &s, V3::new(0.0, 0.0, 0.0), pn, &mut sh, 2)
    };
    let mut alb_map = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        alb_map[i] = if sg_of(gi.pos[i]) > 0.0 { ALB } else { luma(s.prims[0].albedo) };
    }

    let mut rcsv = String::from("view,rough,tries,att,rej_vm_pct,rej_up_pct,fail_pct,fail_px_pct\n");
    // ---- 拒绝统计：每次尝试死在哪儿 ----
    println!("  -- 拒绝统计（正入射，20000 次调用） --");
    println!(
        "  {:<6} {:>6} {:>9} {:>10} {:>10} {:>9}",
        "rough", "tries", "平均尝试", "背面微表面", "折回表面", "全失败"
    );
    for &rg in &[0.20f32, 0.35] {
        let alpha = (rg * rg).max(1e-4);
        for &tries in &[8usize, 32] {
            let mut rng = Rng(0x20a7u32);
            let nn = V3::new(0.0, 1.0, 0.0);
            let v0 = V3::new(0.0, 1.0, 0.0);
            let (mt, rvm, rup, fail) = ggx_reject_stats(&mut rng, nn, v0, alpha, 20000, tries);
            println!(
                "  {:<6.2} {:>6} {:>8.2}× {:>9.2}% {:>9.2}% {:>8.2}%",
                rg, tries, mt, rvm, rup, fail
            );
            rcsv.push_str(&format!("normal,{rg:.2},{tries},{:.2},{rvm:.2},{rup:.2},{fail:.2},0.00\n", mt));
        }
    }

    // ---- 按真实视线的拒绝率：地面镜像素，每像素 16 次调用 ----
    {
        use depth_contract::hybrid::ggx_reject_counts;
        println!("  -- 真实视线下的拒绝率（地面镜像素，每像素 16 次调用） --");
        println!(
            "  {:<6} {:>6} {:>8} {:>9} {:>9} {:>9} {:>10}",
            "rough", "tries", "平均尝试", "背面%", "折回%", "全失败%", "全失败像素%"
        );
        for &rg in &[0.20f32, 0.35] {
            let alpha = (rg * rg).max(1e-4);
            for &tries in &[8usize, 32] {
                let mut rng = Rng(0x30c1u32);
                let (mut att, mut rvm, mut rup, mut fails, mut callspx, mut deadpx, mut npx) =
                    (0u64, 0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
                for i in 0..BW * BH {
                    let nn = gi.normal[i];
                    if gi.prim[i] != 0 || nn.dot(pn) < 0.9 {
                        continue;
                    }
                    let v = (gi.pos[i] - cam.eye).normalize();
                    let (a, b, c, d) = ggx_reject_counts(&mut rng, nn, v, alpha, 16, tries);
                    att += a;
                    rvm += b;
                    rup += c;
                    fails += d;
                    callspx += 16;
                    if d == 16 {
                        deadpx += 1;
                    }
                    npx += 1;
                }
                println!(
                    "  {:<6.2} {:>6} {:>7.2}× {:>8.2}% {:>8.2}% {:>8.2}% {:>9.1}%",
                    rg,
                    tries,
                    att as f64 / callspx.max(1) as f64,
                    rvm as f64 / att.max(1) as f64 * 100.0,
                    rup as f64 / att.max(1) as f64 * 100.0,
                    fails as f64 / callspx.max(1) as f64 * 100.0,
                    deadpx as f64 / npx.max(1) as f64 * 100.0
                );
                rcsv.push_str(&format!(
                    "scene,{rg:.2},{tries},{:.2},{:.2},{:.2},{:.2},{:.1}\n",
                    att as f64 / callspx.max(1) as f64,
                    rvm as f64 / att.max(1) as f64 * 100.0,
                    rup as f64 / att.max(1) as f64 * 100.0,
                    fails as f64 / callspx.max(1) as f64 * 100.0,
                    deadpx as f64 / npx.max(1) as f64 * 100.0
                ));
            }
        }
    }

    let mut csv = String::from("rough,arm,fbn,tries,failprobe,strat,err_pct,err_hit,err_fb,ms\n");
    println!(
        "  {:<6} {:<8} {:>4} {:>6} {:>6} {:>5} {:>8} {:>9} {:>8} {:>6}",
        "rough", "arm", "N", "tries", "失败", "分层", "总量", "命中桶", "兜底桶", "ms"
    );
    // (rough, 名字, N, tries, fail_probe, strat)
    let arms: [(f32, &str, usize, usize, bool, bool); 12] = [
        (0.20, "r8", 8, 8, false, false),
        (0.20, "r8t32", 8, 32, false, false),
        (0.20, "r8t64", 8, 64, false, false),
        (0.20, "r8p", 8, 8, true, false),
        (0.20, "r16t32", 16, 32, false, false),
        (0.20, "s8", 8, 8, false, true),
        (0.35, "r8", 8, 8, false, false),
        (0.35, "r8t32", 8, 32, false, false),
        (0.35, "r8t64", 8, 64, false, false),
        (0.35, "r8p", 8, 8, true, false),
        (0.35, "r16t32", 16, 32, false, false),
        (0.35, "s8", 8, 8, false, true),
    ];
    for &(rg, name, fbn, tries, fprobe, strat) in arms.iter() {
        let map = vec![rg; BW * BH];
        let mut m = MixParams::default();
        m.rough = rg;
        m.cone = 8;
        m.feather_px = 1.0;
        m.truth_cone = TK;
        m.joint_w = true;
        m.fb_n = fbn;
        m.fb_strat = strat;
        m.fb_tries = tries;
        m.fb_fail_probe = fprobe;
        m.fb_switch = 0.15;
        let mut pan = MirrorPanels::new(BW, BH);
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        let st = measure_rough_mix_alb_env(
            &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
            Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
        );
        println!(
            "  {:<6.2} {:<8} {:>4} {:>6} {:>6} {:>5} {:>7.2}% {:>8.2}% {:>7.2}% {:>6.0}",
            rg, name, fbn, tries, if fprobe { "探针" } else { "镜面" },
            if strat { "是" } else { "否" },
            st.err, st.err_hit, st.err_fb, st.ms
        );
        csv.push_str(&format!(
            "{rg:.2},{name},{fbn},{tries},{},{},{:.2},{:.2},{:.2},{:.0}\n",
            if fprobe { 1 } else { 0 },
            if strat { 1 } else { 0 },
            st.err, st.err_hit, st.err_fb, st.ms
        ));
    }
    std::fs::write(out_dir.join("q45.csv"), csv)?;
    std::fs::write(out_dir.join("q45ray.csv"), rcsv)?;
    println!("  已写 q45.csv / q45ray.csv");
    Ok(())
}

fn q46_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_alb_env, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const TK: usize = 64;
    const ALB: f32 = 0.05;

    println!("===== 第四十六格：修 v 的符号，粗糙度线重基线 =====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base.prims.iter().map(|q| Aabb { bmin: q.bmin, bmax: q.bmax }).collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };
    let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
        let a = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };
    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1usize, 1u32, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pc = V3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let pn = V3::new(0.0, 1.0, 0.0);
    let prm = SsrParams::default();
    let (cube, _st) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        capture_gi(&s, pc, 64, &mut sh)
    };
    let (pv, _a, _b) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        planar_view_flip(&cam, &s, V3::new(0.0, 0.0, 0.0), pn, &mut sh, 2)
    };
    let mut alb_map = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        alb_map[i] = if sg_of(gi.pos[i]) > 0.0 { ALB } else { luma(s.prims[0].albedo) };
    }

    let mut rcsv = String::from("rough,mode,fail_pct,mean_ang_deg,npx\n");
    // ---- 修前/修后的采点成功率（地面镜像素，每像素 8 次调用） ----
    {
        use depth_contract::rough::{ggx_reflect, ggx_reflect_in};
        println!("  -- 采点成功率：旧判据 vs 入射语义（地面镜像素，每像素 8 次调用） --");
        println!("  {:<6} {:<8} {:>10} {:>10}", "rough", "判据", "全失败%", "平均张角");

        for &rg in &[0.20f32, 0.35] {
            let alpha = (rg * rg).max(1e-4);
            for &fixed in &[false, true] {
                let mut rng = Rng(0x60c1u32);
                let (mut fails, mut calls, mut npx) = (0u64, 0u64, 0u64);
                let mut ang_sum = 0.0f64;
                let mut ang_n = 0u64;
                for i in 0..BW * BH {
                    let nn = gi.normal[i];
                    if gi.prim[i] != 0 || nn.dot(pn) < 0.9 {
                        continue;
                    }
                    let v = (gi.pos[i] - cam.eye).normalize();
                    let mir = (v - nn * (2.0 * v.dot(nn))).normalize();
                    for _ in 0..8 {
                        let r = if fixed {
                            ggx_reflect_in(&mut rng, nn, v, alpha)
                        } else {
                            ggx_reflect(&mut rng, nn, v, alpha)
                        };
                        match r {
                            None => fails += 1,
                            Some(d) => {
                                ang_sum += d.dot(mir).clamp(-1.0, 1.0).acos().to_degrees() as f64;
                                ang_n += 1;
                            }
                        }
                        calls += 1;
                    }
                    npx += 1;
                }
                let fp = fails as f64 / calls.max(1) as f64 * 100.0;
                let ma = if ang_n > 0 { ang_sum / ang_n as f64 } else { f64::NAN };
                println!(
                    "  {:<6.2} {:<8} {:>9.2}% {:>9.2}° (n={} px)",
                    rg,
                    if fixed { "入射" } else { "旧" },
                    fp, ma, npx
                );
                rcsv.push_str(&format!(
                    "{rg:.2},{},{fp:.2},{ma:.2},{npx}\n",
                    if fixed { "in" } else { "old" }
                ));
            }
        }
    }

    std::fs::write(out_dir.join("q46ray.csv"), rcsv)?;
    let mut csv = String::from("rough,arm,tfix,ffix,fbn,err_pct,err_hit,err_fb,ms\n");
    println!(
        "  {:<6} {:<10} {:>5} {:>5} {:>4} {:>8} {:>9} {:>8} {:>6}",
        "rough", "arm", "真值", "兜底", "N", "总量", "命中桶", "兜底桶", "ms"
    );
    // (rough, 名字, 真值修, 兜底修, N)
    let arms: [(f32, &str, bool, bool, usize); 16] = [
        (0.10, "old", false, false, 8),
        (0.10, "fix8", true, true, 8),
        (0.10, "fix16", true, true, 16),
        (0.20, "old8", false, false, 8),
        (0.20, "old16", false, false, 16),
        (0.20, "tfix", true, false, 8),
        (0.20, "ffix", false, true, 8),
        (0.20, "fix8", true, true, 8),
        (0.20, "fix16", true, true, 16),
        (0.20, "fix32", true, true, 32),
        (0.35, "old8", false, false, 8),
        (0.35, "tfix", true, false, 8),
        (0.35, "ffix", false, true, 8),
        (0.35, "fix8", true, true, 8),
        (0.35, "fix16", true, true, 16),
        (0.35, "fix32", true, true, 32),
    ];
    for &(rg, name, tfix, ffix, fbn) in arms.iter() {
        let map = vec![rg; BW * BH];
        let mut m = MixParams::default();
        m.rough = rg;
        m.cone = 8;
        m.feather_px = 1.0;
        m.truth_cone = TK;
        m.joint_w = true;
        m.fb_n = fbn;
        m.fb_switch = if rg < 0.15 { 0.0 } else { 0.15 };
        m.truth_fix = tfix;
        m.fb_fix = ffix;
        let mut pan = MirrorPanels::new(BW, BH);
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        let st = measure_rough_mix_alb_env(
            &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
            Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
        );
        println!(
            "  {:<6.2} {:<10} {:>5} {:>5} {:>4} {:>7.2}% {:>8.2}% {:>7.2}% {:>6.0}",
            rg, name, if tfix { "修" } else { "旧" }, if ffix { "修" } else { "旧" },
            fbn, st.err, st.err_hit, st.err_fb, st.ms
        );
        csv.push_str(&format!(
            "{rg:.2},{name},{},{},{fbn},{:.2},{:.2},{:.2},{:.0}\n",
            if tfix { 1 } else { 0 },
            if ffix { 1 } else { 0 },
            st.err, st.err_hit, st.err_fb, st.ms
        ));
    }
    std::fs::write(out_dir.join("q46.csv"), csv)?;
    println!("  已写 q46.csv / q46ray.csv");
    Ok(())
}

fn q47_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_alb_env, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const TK: usize = 64;
    const ALB: f32 = 0.05;

    println!("===== 第四十七格：修好的兜底 + 命中整项重算，端到端能不能进 2% =====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base.prims.iter().map(|q| Aabb { bmin: q.bmin, bmax: q.bmax }).collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };
    let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
        let a = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };
    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1usize, 1u32, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pc = V3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let pn = V3::new(0.0, 1.0, 0.0);
    let prm = SsrParams::default();
    let (cube, _st) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        capture_gi(&s, pc, 64, &mut sh)
    };
    let (pv, _a, _b) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        planar_view_flip(&cam, &s, V3::new(0.0, 0.0, 0.0), pn, &mut sh, 2)
    };
    let mut alb_map = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        alb_map[i] = if sg_of(gi.pos[i]) > 0.0 { ALB } else { luma(s.prims[0].albedo) };
    }

    let mut csv = String::from("rough,arm,reshade,full_shade,fbn,fb_switch,err_pct,err_hit,err_fb,ms\n");
    println!(
        "  {:<6} {:<10} {:>6} {:>6} {:>4} {:>5} {:>8} {:>9} {:>8} {:>6}",
        "rough", "arm", "补环境", "整项算", "N", "阈值", "总量", "命中桶", "兜底桶", "ms"
    );
    // (rough, 名字, reshade, full_shade, N, fb_switch)
    let arms: [(f32, &str, bool, bool, usize, f32); 12] = [
        (0.10, "cone", false, false, 8, 0.0),
        (0.10, "planar", false, false, 8, 0.15),
        (0.10, "full", true, true, 8, 0.15),
        (0.10, "full_n0", true, true, 0, 0.15),
        (0.20, "plain", false, false, 8, 0.15),
        (0.20, "reshade", true, false, 8, 0.15),
        (0.20, "full", true, true, 8, 0.15),
        (0.20, "full16", true, true, 16, 0.15),
        (0.35, "plain", false, false, 8, 0.15),
        (0.35, "reshade", true, false, 8, 0.15),
        (0.35, "full", true, true, 8, 0.15),
        (0.35, "full16", true, true, 16, 0.15),
    ];
    for &(rg, name, resh, full, fbn, sw) in arms.iter() {
        let map = vec![rg; BW * BH];
        let mut m = MixParams::default();
        m.rough = rg;
        m.cone = 8;
        m.feather_px = 1.0;
        m.truth_cone = TK;
        m.joint_w = true;
        m.fb_n = fbn;
        m.fb_switch = sw;
        m.truth_fix = true;
        m.fb_fix = true;
        m.reshade = resh;
        m.full_shade = full;
        let mut pan = MirrorPanels::new(BW, BH);
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        let st = measure_rough_mix_alb_env(
            &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
            Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
        );
        println!(
            "  {:<6.2} {:<10} {:>6} {:>6} {:>4} {:>5.2} {:>7.2}% {:>8.2}% {:>7.2}% {:>6.0}",
            rg, name, if resh { "是" } else { "否" }, if full { "是" } else { "否" },
            fbn, sw, st.err, st.err_hit, st.err_fb, st.ms
        );
        csv.push_str(&format!(
            "{rg:.2},{name},{},{},{fbn},{sw:.2},{:.2},{:.2},{:.2},{:.0}\n",
            if resh { 1 } else { 0 },
            if full { 1 } else { 0 },
            st.err, st.err_hit, st.err_fb, st.ms
        ));
    }
    std::fs::write(out_dir.join("q47.csv"), csv)?;
    println!("  已写 q47.csv");
    Ok(())
}

fn q48_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_alb_env, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const TK: usize = 64;
    const ALB: f32 = 0.05;

    println!("===== 第四十八格：命中桶还能不能再往 0.97% 压（太阳样本 / 求值点）=====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base.prims.iter().map(|q| Aabb { bmin: q.bmin, bmax: q.bmax }).collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };
    let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
        let a = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };
    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1usize, 1u32, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pc = V3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let pn = V3::new(0.0, 1.0, 0.0);
    let prm = SsrParams::default();
    let (cube, _st) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        capture_gi(&s, pc, 64, &mut sh)
    };
    let (pv, _a, _b) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        planar_view_flip(&cam, &s, V3::new(0.0, 0.0, 0.0), pn, &mut sh, 2)
    };
    let mut alb_map = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        alb_map[i] = if sg_of(gi.pos[i]) > 0.0 { ALB } else { luma(s.prims[0].albedo) };
    }

    let mut csv = String::from("rough,arm,full_sun,px_center,err_pct,err_hit,err_fb,ms\n");
    println!(
        "  {:<6} {:<8} {:>5} {:>7} {:>8} {:>9} {:>8} {:>6}",
        "rough", "arm", "太阳spp", "求值点", "总量", "命中桶", "兜底桶", "ms"
    );
    // (rough, 名字, 太阳 spp, 像素中心)
    let arms: [(f32, &str, usize, bool); 11] = [
        (0.10, "s8", 8, false),
        (0.10, "s32", 32, false),
        (0.10, "s64", 64, false),
        (0.10, "s64px", 64, true),
        (0.20, "s8", 8, false),
        (0.20, "s32", 32, false),
        (0.20, "s64", 64, false),
        (0.20, "s64px", 64, true),
        (0.35, "s8", 8, false),
        (0.35, "s32", 32, false),
        (0.35, "s64", 64, false),
    ];
    for &(rg, name, sun, px) in arms.iter() {
        let map = vec![rg; BW * BH];
        let mut m = MixParams::default();
        m.rough = rg;
        m.cone = 8;
        m.feather_px = 1.0;
        m.truth_cone = TK;
        m.joint_w = true;
        m.fb_n = 8;
        m.fb_switch = 0.15;
        m.truth_fix = true;
        m.fb_fix = true;
        m.reshade = true;
        m.full_shade = true;
        m.full_sun = sun;
        m.full_px_center = px;
        let mut pan = MirrorPanels::new(BW, BH);
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        let st = measure_rough_mix_alb_env(
            &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
            Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
        );
        println!(
            "  {:<6.2} {:<8} {:>5} {:>7} {:>7.2}% {:>8.2}% {:>7.2}% {:>6.0}",
            rg, name, sun, if px { "像素中心" } else { "命中点" },
            st.err, st.err_hit, st.err_fb, st.ms
        );
        csv.push_str(&format!(
            "{rg:.2},{name},{sun},{},{:.2},{:.2},{:.2},{:.0}\n",
            if px { 1 } else { 0 },
            st.err, st.err_hit, st.err_fb, st.ms
        ));
    }
    // ---- 真值采样数再扫描：残余到底是"参照没收敛"还是"真差异" ----
    println!("  -- 真值锥采样数再扫描（full_shade, 太阳 8, 命中点） --");
    println!("  {:<6} {:>7} {:>8} {:>9} {:>8}", "rough", "truthTK", "总量", "命中桶", "兜底桶");
    let mut rcsv = String::from("rough,truth_tk,err_pct,err_hit,err_fb,ms\n");
    for &rg in &[0.10f32, 0.20] {
        for &tk in &[64usize, 128, 256] {
            let map = vec![rg; BW * BH];
            let mut m = MixParams::default();
            m.rough = rg;
            m.cone = 8;
            m.feather_px = 1.0;
            m.truth_cone = tk;
            m.joint_w = true;
            m.fb_n = 8;
            m.fb_switch = 0.15;
            m.truth_fix = true;
            m.fb_fix = true;
            m.reshade = true;
            m.full_shade = true;
            m.full_sun = 8;
            let mut pan = MirrorPanels::new(BW, BH);
            let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
            let st = measure_rough_mix_alb_env(
                &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
                Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
            );
            println!(
                "  {:<6.2} {:>7} {:>7.2}% {:>8.2}% {:>7.2}%",
                rg, tk, st.err, st.err_hit, st.err_fb
            );
            rcsv.push_str(&format!("{rg:.2},{tk},{:.2},{:.2},{:.2},{:.0}\n", st.err, st.err_hit, st.err_fb, st.ms));
        }
    }
    std::fs::write(out_dir.join("q48tk.csv"), rcsv)?;
    std::fs::write(out_dir.join("q48.csv"), csv)?;
    println!("  已写 q48.csv / q48tk.csv");
    Ok(())
}

fn q49_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_alb_env, oracle_stats, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const ALB: f32 = 0.05;

    println!("===== 第四十九格：命中桶到底剩下什么——几何 / 着色函数 / 蒙特卡洛 =====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base.prims.iter().map(|q| Aabb { bmin: q.bmin, bmax: q.bmax }).collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };
    let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
        let a = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };
    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1usize, 1u32, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pc = V3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let pn = V3::new(0.0, 1.0, 0.0);
    let prm = SsrParams::default();
    let (cube, _st) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        capture_gi(&s, pc, 64, &mut sh)
    };
    let (pv, _a, _b) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        planar_view_flip(&cam, &s, V3::new(0.0, 0.0, 0.0), pn, &mut sh, 2)
    };
    let mut alb_map = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        alb_map[i] = if sg_of(gi.pos[i]) > 0.0 { ALB } else { luma(s.prims[0].albedo) };
    }

    let mut csv = String::from(
        "rough,arm,oracle,cone,truth_tk,sun,same_stream,err_pct,err_hit,err_fb,\
         hpos_p50_mm,hpos_p95_mm,prim_bad_pct,miss,n_ray,ms,inner_pct,edge_pct\n",
    );
    println!(
        "  {:<6} {:<14} {:>3} {:>3} {:>3} {:>3} {:>7} {:>8} {:>6} {:>7} {:>7} {:>6} {:>5} {:>6} {:>6} {:>7} {:>7}",
        "rough", "臂", "K", "TK", "sun", "流", "总量", "命中桶", "兜底", "位置p50", "位置p95", "图元坏", "假阳", "ray", "ms", "掩码内", "掩码边"
    );
    // (rough, 名字, full_oracle, cone, truth_tk, sun, same_stream)
    let arms: [(f32, &str, u8, usize, usize, usize, bool); 23] = [
        (0.10, "基线", 0, 8, 64, 8, false),
        (0.10, "全换", 1, 8, 64, 8, false),
        (0.10, "只换位置", 2, 8, 64, 8, false),
        (0.10, "只换法线图元", 3, 8, 64, 8, false),
        (0.10, "真几何原着色", 4, 8, 64, 8, false),
        (0.10, "c16", 0, 16, 64, 8, false),
        (0.10, "c32", 0, 32, 64, 8, false),
        (0.10, "c64", 0, 64, 64, 8, false),
        (0.10, "c64tk256", 0, 64, 256, 8, false),
        (0.10, "同流null", 0, 8, 8, 1, true),
        (0.20, "基线", 0, 8, 64, 8, false),
        (0.20, "全换", 1, 8, 64, 8, false),
        (0.20, "只换位置", 2, 8, 64, 8, false),
        (0.20, "只换法线图元", 3, 8, 64, 8, false),
        (0.20, "真几何原着色", 4, 8, 64, 8, false),
        (0.20, "c16", 0, 16, 64, 8, false),
        (0.20, "c32", 0, 32, 64, 8, false),
        (0.20, "c64", 0, 64, 64, 8, false),
        (0.20, "c64tk256", 0, 64, 256, 8, false),
        (0.20, "同流null", 0, 8, 8, 1, true),
        (0.35, "基线", 0, 8, 64, 8, false),
        (0.35, "全换", 1, 8, 64, 8, false),
        (0.35, "真几何原着色", 4, 8, 64, 8, false),
    ];
    for &(rg, name, oracle, cone, tk, sun, same) in arms.iter() {
        let map = vec![rg; BW * BH];
        let mut m = MixParams::default();
        m.rough = rg;
        m.cone = cone;
        m.feather_px = 1.0;
        m.truth_cone = tk;
        m.joint_w = true;
        m.fb_n = 8;
        m.fb_switch = 0.15;
        m.truth_fix = true;
        m.fb_fix = true;
        m.reshade = true;
        m.full_shade = true;
        m.full_sun = sun;
        m.full_oracle = oracle;
        m.same_stream = same;
        let mut pan = MirrorPanels::new(BW, BH);
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        let st = measure_rough_mix_alb_env(
            &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
            Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
        );
        // 内部/边界拆分：3×3 邻域全在反射掩码里才算"内部"
        let msk: Vec<bool> = (0..BW * BH)
            .map(|i| gi.prim[i] == 0 && gi.normal[i].dot(pn) >= 0.9)
            .collect();
        let (mut ti, mut ai, mut tb, mut ab) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        for y in 0..BH {
            for x in 0..BW {
                let i = y * BW + x;
                if !msk[i] {
                    continue;
                }
                let mut inner = x > 0 && y > 0 && x + 1 < BW && y + 1 < BH;
                if inner {
                    for dy in 0..3 {
                        for dx in 0..3 {
                            let j = (y + dy - 1) * BW + (x + dx - 1);
                            if !msk[j] {
                                inner = false;
                            }
                        }
                    }
                }
                let tl = luma(pan.truth[i]) as f64;
                let hl = luma(pan.par[i]) as f64;
                let d = (hl - tl).abs();
                if inner {
                    ti += tl;
                    ai += d;
                } else {
                    tb += tl;
                    ab += d;
                }
            }
        }
        let pi = if ti > 1e-12 { ai / ti * 100.0 } else { 0.0 };
        let pb = if tb > 1e-12 { ab / tb * 100.0 } else { 0.0 };
        let (p50, p95, bad, miss, nr) = if oracle > 0 {
            oracle_stats()
        } else {
            (0.0, 0.0, 0.0, 0, 0)
        };
        println!(
            "  {:<6.2} {:<14} {:>3} {:>3} {:>3} {:>3} {:>6.2}% {:>7.2}% {:>5.2}% {:>7.1} {:>7.1} {:>5.1}% {:>5} {:>6} {:>6.0} {:>6.2}% {:>6.2}%",
            rg, name, cone, tk, sun, if same { "同" } else { "异" }, st.err, st.err_hit, st.err_fb,
            p50, p95, bad, miss, nr, st.ms, pi, pb
        );
        csv.push_str(&format!(
            "{rg:.2},{name},{oracle},{cone},{tk},{sun},{},{:.2},{:.2},{:.2},{:.1},{:.1},{:.1},{},{},{:.0},{pi:.2},{pb:.2}\n",
            if same { 1 } else { 0 }, st.err, st.err_hit, st.err_fb, p50, p95, bad, miss, nr, st.ms
        ));
    }
    std::fs::write(out_dir.join("q49.csv"), csv)?;
    println!("  已写 q49.csv");
    Ok(())
}

fn q50_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_alb_env, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const ALB: f32 = 0.05;

    println!("===== 第五十格：把分层采样移植到入射语义，两端都用 =====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base.prims.iter().map(|q| Aabb { bmin: q.bmin, bmax: q.bmax }).collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };
    let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
        let a = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };
    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1usize, 1u32, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pc = V3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let pn = V3::new(0.0, 1.0, 0.0);
    let prm = SsrParams::default();
    let (cube, _st) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        capture_gi(&s, pc, 64, &mut sh)
    };
    let (pv, _a, _b) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        planar_view_flip(&cam, &s, V3::new(0.0, 0.0, 0.0), pn, &mut sh, 2)
    };
    let mut alb_map = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        alb_map[i] = if sg_of(gi.pos[i]) > 0.0 { ALB } else { luma(s.prims[0].albedo) };
    }

    let mut csv = String::from("rough,arm,strat,cone,truth_tk,err_pct,err_hit,err_fb,ms,inner_pct,edge_pct\n");
    println!(
        "  {:<6} {:<16} {:>5} {:>3} {:>3} {:>8} {:>8} {:>7} {:>6} {:>8} {:>8}",
        "rough", "臂", "分层", "K", "TK", "总量", "命中桶", "兜底", "ms", "掩码内", "掩码边"
    );
    // (rough, 名字, strat_mode, cone, truth_tk)
    let arms: [(f32, &str, u8, usize, usize); 18] = [
        (0.10, "基线", 0, 8, 64),
        (0.10, "两端分层", 1, 8, 64),
        (0.10, "只近似分层", 2, 8, 64),
        (0.10, "两端分层K16", 1, 16, 64),
        (0.10, "两端分层K4", 1, 4, 64),
        (0.10, "两端分层TK256", 1, 8, 256),
        (0.20, "基线", 0, 8, 64),
        (0.20, "两端分层", 1, 8, 64),
        (0.20, "只近似分层", 2, 8, 64),
        (0.20, "两端分层K16", 1, 16, 64),
        (0.20, "两端分层K4", 1, 4, 64),
        (0.20, "两端分层TK256", 1, 8, 256),
        (0.35, "基线", 0, 8, 64),
        (0.35, "两端分层", 1, 8, 64),
        (0.35, "只近似分层", 2, 8, 64),
        (0.35, "两端分层K16", 1, 16, 64),
        (0.35, "两端分层K4", 1, 4, 64),
        (0.35, "两端分层TK256", 1, 8, 256),
    ];
    for &(rg, name, strat, cone, tk) in arms.iter() {
        let map = vec![rg; BW * BH];
        let mut m = MixParams::default();
        m.rough = rg;
        m.cone = cone;
        m.feather_px = 1.0;
        m.truth_cone = tk;
        m.joint_w = true;
        m.fb_n = 8;
        m.fb_switch = 0.15;
        m.truth_fix = true;
        m.fb_fix = true;
        m.reshade = true;
        m.full_shade = true;
        m.full_sun = 8;
        m.strat_mode = strat;
        let mut pan = MirrorPanels::new(BW, BH);
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        let st = measure_rough_mix_alb_env(
            &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
            Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
        );
        let msk: Vec<bool> = (0..BW * BH)
            .map(|i| gi.prim[i] == 0 && gi.normal[i].dot(pn) >= 0.9)
            .collect();
        let (mut ti, mut ai, mut tb, mut ab) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        for y in 0..BH {
            for x in 0..BW {
                let i = y * BW + x;
                if !msk[i] {
                    continue;
                }
                let mut inner = x > 0 && y > 0 && x + 1 < BW && y + 1 < BH;
                if inner {
                    for dy in 0..3 {
                        for dx in 0..3 {
                            if !msk[(y + dy - 1) * BW + (x + dx - 1)] {
                                inner = false;
                            }
                        }
                    }
                }
                let tl = luma(pan.truth[i]) as f64;
                let d = (luma(pan.par[i]) as f64 - tl).abs();
                if inner {
                    ti += tl;
                    ai += d;
                } else {
                    tb += tl;
                    ab += d;
                }
            }
        }
        let pi = if ti > 1e-12 { ai / ti * 100.0 } else { 0.0 };
        let pb = if tb > 1e-12 { ab / tb * 100.0 } else { 0.0 };
        println!(
            "  {:<6.2} {:<16} {:>5} {:>3} {:>3} {:>7.2}% {:>7.2}% {:>6.2}% {:>6.0} {:>7.2}% {:>7.2}%",
            rg, name, strat, cone, tk, st.err, st.err_hit, st.err_fb, st.ms, pi, pb
        );
        csv.push_str(&format!(
            "{rg:.2},{name},{strat},{cone},{tk},{:.2},{:.2},{:.2},{:.0},{pi:.2},{pb:.2}\n",
            st.err, st.err_hit, st.err_fb, st.ms
        ));
    }
    std::fs::write(out_dir.join("q50.csv"), csv)?;
    println!("  已写 q50.csv");
    Ok(())
}

fn q51_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_alb_env, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const ALB: f32 = 0.05;
    const NMAX: usize = 16;

    println!("===== 第五十一格：跨帧累积——方差还是偏差？ =====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base.prims.iter().map(|q| Aabb { bmin: q.bmin, bmax: q.bmax }).collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };
    let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
        let a = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };
    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1usize, 1u32, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pc = V3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let pn = V3::new(0.0, 1.0, 0.0);
    let prm = SsrParams::default();
    let (cube, _st) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        capture_gi(&s, pc, 64, &mut sh)
    };
    let (pv, _a, _b) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        planar_view_flip(&cam, &s, V3::new(0.0, 0.0, 0.0), pn, &mut sh, 2)
    };
    let mut alb_map = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        alb_map[i] = if sg_of(gi.pos[i]) > 0.0 { ALB } else { luma(s.prims[0].albedo) };
    }
    let msk: Vec<bool> = (0..BW * BH)
        .map(|i| gi.prim[i] == 0 && gi.normal[i].dot(pn) >= 0.9)
        .collect();

    // 内部判据：3×3 邻域全在掩码里
    let inner_map: Vec<bool> = (0..BW * BH)
        .map(|i| {
            let (x, y) = (i % BW, i / BW);
            if !msk[i] || x == 0 || y == 0 || x + 1 >= BW || y + 1 >= BH {
                return false;
            }
            let mut ok = true;
            for dy in 0..3 {
                for dx in 0..3 {
                    if !msk[(y + dy - 1) * BW + (x + dx - 1)] {
                        ok = false;
                    }
                }
            }
            ok
        })
        .collect();

    let mut csv = String::from("rough,feather,frames,err_pct,ratio_over_1f,inner_pct,edge_pct\n");
    println!(
        "  {:<6} {:>4} {:>3} {:>8} {:>9} {:>8} {:>8} {:>8}",
        "rough", "羽化", "帧数", "总量", "相对单帧", "理论1/√N", "掩码内", "掩码边"
    );

    for &(rg, fth) in &[(0.10f32, 1.0f32), (0.10, 0.0), (0.20, 1.0), (0.20, 0.0), (0.35, 1.0), (0.35, 0.0)] {
        let map = vec![rg; BW * BH];
        let mut m = MixParams::default();
        m.rough = rg;
        m.cone = 8;
        m.feather_px = fth;
        m.truth_cone = 256;
        m.joint_w = true;
        m.fb_n = 8;
        m.fb_switch = 0.15;
        m.truth_fix = true;
        m.fb_fix = true;
        m.reshade = true;
        m.full_shade = true;
        m.full_sun = 8;
        let mut pan = MirrorPanels::new(BW, BH);
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        let _st = measure_rough_mix_alb_env(
            &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
            Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
        );
        let reference: Vec<V3> = pan.truth.clone();

        let mut acc = vec![V3::new(0.0, 0.0, 0.0); BW * BH];
        let mut e1 = 0.0f64;
        let mut ms_sum = 0.0f64;
        for f in 0..NMAX {
            let mut mf = m;
            mf.truth_cone = 1;
            mf.seed = 0x20a7u32.wrapping_add((f as u32).wrapping_mul(0x9e37_79b1));
            let mut pan = MirrorPanels::new(BW, BH);
            let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
            let stf = measure_rough_mix_alb_env(
                &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &mf,
                Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
            );
            ms_sum += stf.ms;
            for i in 0..BW * BH {
                acc[i] = acc[i] + pan.par[i];
            }
            let nf = (f + 1) as f32;
            let mut tr = 0.0f64;
            let mut ab = 0.0f64;
            for i in 0..BW * BH {
                if !msk[i] {
                    continue;
                }
                let tl = luma(reference[i]) as f64;
                let hl = luma(acc[i] * (1.0 / nf)) as f64;
                tr += tl;
                ab += (hl - tl).abs();
            }
            let e = if tr > 1e-12 { ab / tr * 100.0 } else { 0.0 };
            // 内部/边界拆分
            let (mut ti, mut ai, mut tb, mut ab2) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
            for i in 0..BW * BH {
                if !msk[i] {
                    continue;
                }
                let tl = luma(reference[i]) as f64;
                let d = (luma(acc[i] * (1.0 / nf)) as f64 - tl).abs();
                if inner_map[i] {
                    ti += tl;
                    ai += d;
                } else {
                    tb += tl;
                    ab2 += d;
                }
            }
            let pi = if ti > 1e-12 { ai / ti * 100.0 } else { 0.0 };
            let pb = if tb > 1e-12 { ab2 / tb * 100.0 } else { 0.0 };
            if f == 0 {
                e1 = e;
            }
            if (nf as usize).is_power_of_two() {
                let ratio = if e1 > 1e-12 { e / e1 } else { 0.0 };
                println!(
                    "  {:<6.2} {:>4.1} {:>3} {:>7.2}% {:>8.2}× {:>8.2}× {:>7.2}% {:>7.2}%",
                    rg, fth, nf as usize, e, ratio, 1.0 / (nf as f64).sqrt(), pi, pb
                );
                csv.push_str(&format!(
                    "{rg:.2},{fth:.1},{},{e:.2},{ratio:.3},{pi:.2},{pb:.2}\n",
                    nf as usize
                ));
            }
        }
        println!("  {:<6.2} 羽化 {fth:.1} 单帧耗时均值 {:.0} ms", rg, ms_sum / NMAX as f64);
    }
    std::fs::write(out_dir.join("q51.csv"), csv)?;
    println!("  已写 q51.csv");
    Ok(())
}
fn q52_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_alb_env, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const ALB: f32 = 0.05;
    const NMAX: usize = 8;

    println!("===== 第五十二格：羽化到底该怎么写（卷积 / 只糊权重 / 糊结果）=====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base.prims.iter().map(|q| Aabb { bmin: q.bmin, bmax: q.bmax }).collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };
    let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
        let a = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };
    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1usize, 1u32, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pc = V3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let pn = V3::new(0.0, 1.0, 0.0);
    let prm = SsrParams::default();
    let (cube, _st) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        capture_gi(&s, pc, 64, &mut sh)
    };
    let (pv, _a, _b) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        planar_view_flip(&cam, &s, V3::new(0.0, 0.0, 0.0), pn, &mut sh, 2)
    };
    let mut alb_map = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        alb_map[i] = if sg_of(gi.pos[i]) > 0.0 { ALB } else { luma(s.prims[0].albedo) };
    }
    let msk: Vec<bool> = (0..BW * BH)
        .map(|i| gi.prim[i] == 0 && gi.normal[i].dot(pn) >= 0.9)
        .collect();
    let inner_map: Vec<bool> = (0..BW * BH)
        .map(|i| {
            let (x, y) = (i % BW, i / BW);
            if !msk[i] || x == 0 || y == 0 || x + 1 >= BW || y + 1 >= BH {
                return false;
            }
            let mut ok = true;
            for dy in 0..3 {
                for dx in 0..3 {
                    if !msk[(y + dy - 1) * BW + (x + dx - 1)] {
                        ok = false;
                    }
                }
            }
            ok
        })
        .collect();

    let mut csv = String::from("rough,mode,frames,err_pct,inner_pct,edge_pct\n");
    println!(
        "  {:<6} {:<14} {:>3} {:>8} {:>8} {:>8}",
        "rough", "羽化写法", "帧数", "总量", "掩码内", "掩码边"
    );
    let names = ["归一化卷积", "只糊权重", "糊结果"];

    for &rg in &[0.10f32, 0.20, 0.35] {
        for mode in 0u8..3 {
            let map = vec![rg; BW * BH];
            let mut m = MixParams::default();
            m.rough = rg;
            m.cone = 8;
            m.feather_px = 1.0;
            m.feather_mode = mode;
            m.truth_cone = 256;
            m.joint_w = true;
            m.fb_n = 8;
            m.fb_switch = 0.15;
            m.truth_fix = true;
            m.fb_fix = true;
            m.reshade = true;
            m.full_shade = true;
            m.full_sun = 8;
            let mut pan = MirrorPanels::new(BW, BH);
            let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
            let _st = measure_rough_mix_alb_env(
                &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
                Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
            );
            let reference: Vec<V3> = pan.truth.clone();

            let mut acc = vec![V3::new(0.0, 0.0, 0.0); BW * BH];
            for f in 0..NMAX {
                let mut mf = m;
                mf.truth_cone = 1;
                mf.seed = 0x20a7u32.wrapping_add((f as u32).wrapping_mul(0x9e37_79b1));
                let mut pan = MirrorPanels::new(BW, BH);
                let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
                let _stf = measure_rough_mix_alb_env(
                    &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &mf,
                    Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
                );
                for i in 0..BW * BH {
                    acc[i] = acc[i] + pan.par[i];
                }
                let nf = (f + 1) as f32;
                if (nf as usize) == 1 || (nf as usize) == NMAX {
                    let mut tr = 0.0f64;
                    let mut ab = 0.0f64;
                    let (mut ti, mut ai, mut tb, mut ab2) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
                    for i in 0..BW * BH {
                        if !msk[i] {
                            continue;
                        }
                        let tl = luma(reference[i]) as f64;
                        let hl = luma(acc[i] * (1.0 / nf)) as f64;
                        let d = (hl - tl).abs();
                        tr += tl;
                        ab += d;
                        if inner_map[i] {
                            ti += tl;
                            ai += d;
                        } else {
                            tb += tl;
                            ab2 += d;
                        }
                    }
                    let e = if tr > 1e-12 { ab / tr * 100.0 } else { 0.0 };
                    let pi = if ti > 1e-12 { ai / ti * 100.0 } else { 0.0 };
                    let pb = if tb > 1e-12 { ab2 / tb * 100.0 } else { 0.0 };
                    println!(
                        "  {:<6.2} {:<14} {:>3} {:>7.2}% {:>7.2}% {:>7.2}%",
                        rg, names[mode as usize], nf as usize, e, pi, pb
                    );
                    csv.push_str(&format!("{rg:.2},{mode},{},{e:.2},{pi:.2},{pb:.2}\n", nf as usize));
                }
            }
        }
    }
    std::fs::write(out_dir.join("q52.csv"), csv)?;
    println!("  已写 q52.csv");
    Ok(())
}
fn q53_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_alb_env, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const ALB: f32 = 0.05;
    const NMAX: usize = 8;

    println!("===== 第五十三格：只糊权重下的 σ 扫描（0.5 / 1 / 2 / 3）=====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base.prims.iter().map(|q| Aabb { bmin: q.bmin, bmax: q.bmax }).collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };
    let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
        let a = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };
    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1usize, 1u32, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pc = V3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let pn = V3::new(0.0, 1.0, 0.0);
    let prm = SsrParams::default();
    let (cube, _st) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        capture_gi(&s, pc, 64, &mut sh)
    };
    let (pv, _a, _b) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        planar_view_flip(&cam, &s, V3::new(0.0, 0.0, 0.0), pn, &mut sh, 2)
    };
    let mut alb_map = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        alb_map[i] = if sg_of(gi.pos[i]) > 0.0 { ALB } else { luma(s.prims[0].albedo) };
    }
    let msk: Vec<bool> = (0..BW * BH)
        .map(|i| gi.prim[i] == 0 && gi.normal[i].dot(pn) >= 0.9)
        .collect();
    let inner_map: Vec<bool> = (0..BW * BH)
        .map(|i| {
            let (x, y) = (i % BW, i / BW);
            if !msk[i] || x == 0 || y == 0 || x + 1 >= BW || y + 1 >= BH {
                return false;
            }
            let mut ok = true;
            for dy in 0..3 {
                for dx in 0..3 {
                    if !msk[(y + dy - 1) * BW + (x + dx - 1)] {
                        ok = false;
                    }
                }
            }
            ok
        })
        .collect();

    let mut csv = String::from("rough,sigma,frames,err_pct,inner_pct,edge_pct\n");
    println!(
        "  {:<6} {:>5} {:>3} {:>8} {:>8} {:>8} {:>8}",
        "rough", "σ", "帧数", "总量", "1帧", "掩码内", "掩码边"
    );

    for &rg in &[0.10f32, 0.20, 0.35] {
        for &sg in &[0.5f32, 1.0, 2.0, 3.0] {
            let map = vec![rg; BW * BH];
            let mut m = MixParams::default();
            m.rough = rg;
            m.cone = 8;
            m.feather_px = sg;
            m.feather_mode = 1;
            m.truth_cone = 256;
            m.joint_w = true;
            m.fb_n = 8;
            m.fb_switch = 0.15;
            m.truth_fix = true;
            m.fb_fix = true;
            m.reshade = true;
            m.full_shade = true;
            m.full_sun = 8;
            let mut pan = MirrorPanels::new(BW, BH);
            let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
            let _st = measure_rough_mix_alb_env(
                &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
                Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
            );
            let reference: Vec<V3> = pan.truth.clone();

            let mut acc = vec![V3::new(0.0, 0.0, 0.0); BW * BH];
            let mut e1 = 0.0f64;
            for f in 0..NMAX {
                let mut mf = m;
                mf.truth_cone = 1;
                mf.seed = 0x20a7u32.wrapping_add((f as u32).wrapping_mul(0x9e37_79b1));
                let mut pan = MirrorPanels::new(BW, BH);
                let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
                let _stf = measure_rough_mix_alb_env(
                    &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &mf,
                    Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
                );
                for i in 0..BW * BH {
                    acc[i] = acc[i] + pan.par[i];
                }
                let nf = (f + 1) as f32;
                if (nf as usize) == 1 || (nf as usize) == NMAX {
                    let (mut tr, mut ab) = (0.0f64, 0.0f64);
                    let (mut ti, mut ai, mut tb, mut ab2) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
                    for i in 0..BW * BH {
                        if !msk[i] {
                            continue;
                        }
                        let tl = luma(reference[i]) as f64;
                        let d = (luma(acc[i] * (1.0 / nf)) as f64 - tl).abs();
                        tr += tl;
                        ab += d;
                        if inner_map[i] {
                            ti += tl;
                            ai += d;
                        } else {
                            tb += tl;
                            ab2 += d;
                        }
                    }
                    let e = if tr > 1e-12 { ab / tr * 100.0 } else { 0.0 };
                    let pi = if ti > 1e-12 { ai / ti * 100.0 } else { 0.0 };
                    let pb = if tb > 1e-12 { ab2 / tb * 100.0 } else { 0.0 };
                    if (nf as usize) == 1 {
                        e1 = e;
                        println!(
                            "  {:<6.2} {:>5.1} {:>3} {:>7.2}% {:>7.2}% {:>7.2}% {:>7.2}%",
                            rg, sg, nf as usize, e, e1, pi, pb
                        );
                    } else {
                        println!(
                            "  {:<6.2} {:>5.1} {:>3} {:>7.2}% {:>7.2}% {:>7.2}% {:>7.2}%",
                            rg, sg, nf as usize, e, e1, pi, pb
                        );
                    }
                    csv.push_str(&format!("{rg:.2},{sg:.1},{},{e:.2},{pi:.2},{pb:.2}\n", nf as usize));
                }
            }
        }
    }
    std::fs::write(out_dir.join("q53.csv"), csv)?;
    println!("  已写 q53.csv");
    Ok(())
}
fn q54_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::gi::{luma, render_gi_env, tonemap, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_alb_env, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const ALB: f32 = 0.05;
    const NMAX: usize = 8;

    println!("===== 第五十四格：定稿配置的端到端表 + 出图 =====");

    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<Aabb> = base.prims.iter().map(|q| Aabb { bmin: q.bmin, bmax: q.bmax }).collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let probe_scene = Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &probe_scene, &tris, I::v3(-1.2, 0.3, -1.2), I::v3(1.2, 1.2, 1.2), [5, 3, 4], 128,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: V3, n: V3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: V3| -> f32 { p.x * ca + p.z * sa };
    let shade = |q: V3, nq: V3, prim: usize, rng: &mut Rng| -> V3 {
        let a = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        V3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };
    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1usize, 1u32, &|_, _| V3::new(0.0, 0.0, 0.0));
    let pc = V3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (V3::new(-6.98, 0.0, -6.98), V3::new(4.40, 3.20, 6.98));
    let pn = V3::new(0.0, 1.0, 0.0);
    let prm = SsrParams::default();
    let (cube, _st) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        capture_gi(&s, pc, 64, &mut sh)
    };
    let (pv, _a, _b) = {
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        planar_view_flip(&cam, &s, V3::new(0.0, 0.0, 0.0), pn, &mut sh, 2)
    };
    let mut alb_map = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        alb_map[i] = if sg_of(gi.pos[i]) > 0.0 { ALB } else { luma(s.prims[0].albedo) };
    }
    let msk: Vec<bool> = (0..BW * BH)
        .map(|i| gi.prim[i] == 0 && gi.normal[i].dot(pn) >= 0.9)
        .collect();

    let mut csv = String::from("rough,frames,err_pct,inner_pct,edge_pct,ms\n");
    println!(
        "  {:<6} {:>3} {:>8} {:>8} {:>8} {:>7}",
        "rough", "帧数", "总量", "掩码内", "掩码边", "ms"
    );

    let mut rows: Vec<Vec<u8>> = Vec::new();
    let (mut crop_w, mut crop_h) = (2usize, 2usize);
    for &rg in &[0.10f32, 0.20, 0.35] {
        let map = vec![rg; BW * BH];
        let m = MixParams::finalized(rg);
        let mut pan = MirrorPanels::new(BW, BH);
        let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
        let _st = measure_rough_mix_alb_env(
            &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
            Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
        );
        let reference: Vec<V3> = pan.truth.clone();

        let mut acc = vec![V3::new(0.0, 0.0, 0.0); BW * BH];
        let mut frame1: Vec<V3> = vec![V3::new(0.0, 0.0, 0.0); BW * BH];
        let mut ms_sum = 0.0f64;
        for f in 0..NMAX {
            let mut mf = m;
            mf.truth_cone = 1;
            mf.seed = 0x20a7u32.wrapping_add((f as u32).wrapping_mul(0x9e37_79b1));
            let mut pan = MirrorPanels::new(BW, BH);
            let mut sh = |q: V3, n: V3, pr: usize, rng: &mut Rng| shade(q, n, pr, rng);
            let stf = measure_rough_mix_alb_env(
                &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &mf,
                Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
            );
            ms_sum += stf.ms;
            if f == 0 {
                frame1 = pan.par.clone();
            }
            for i in 0..BW * BH {
                acc[i] = acc[i] + pan.par[i];
            }
            let nf = (f + 1) as f32;
            if (nf as usize) == 1 || (nf as usize) == NMAX {
                let (mut tr, mut ab) = (0.0f64, 0.0f64);
                let (mut ti, mut ai, mut tb, mut ab2) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
                for i in 0..BW * BH {
                    if !msk[i] {
                        continue;
                    }
                    let tl = luma(reference[i]) as f64;
                    let d = (luma(acc[i] * (1.0 / nf)) as f64 - tl).abs();
                    tr += tl;
                    ab += d;
                    let (x, y) = (i % BW, i / BW);
                    let inner = x > 0 && y > 0 && x + 1 < BW && y + 1 < BH
                        && (-1..=1).all(|dy| (-1..=1).all(|dx| msk[((y as isize + dy) as usize) * BW + ((x as isize + dx) as usize)]));
                    if inner {
                        ti += tl;
                        ai += d;
                    } else {
                        tb += tl;
                        ab2 += d;
                    }
                }
                let e = if tr > 1e-12 { ab / tr * 100.0 } else { 0.0 };
                let pi = if ti > 1e-12 { ai / ti * 100.0 } else { 0.0 };
                let pb = if tb > 1e-12 { ab2 / tb * 100.0 } else { 0.0 };
                let ms = if nf as usize == 1 { ms_sum } else { ms_sum / NMAX as f64 };
                println!(
                    "  {:<6.2} {:>3} {:>7.2}% {:>7.2}% {:>7.2}% {:>6.0}",
                    rg, nf as usize, e, pi, pb, ms
                );
                csv.push_str(&format!("{rg:.2},{},{e:.2},{pi:.2},{pb:.2},{ms:.0}\n", nf as usize));
            }
        }

        // 出图：真值 | 单帧 | 8 帧（裁到掩码外接框，三档粗糙器竖着叠）
        let (mut mnx, mut mxx, mut mny, mut mxy) = (BW, 0usize, BH, 0usize);
        for i in 0..BW * BH {
            if msk[i] {
                let (x, y) = (i % BW, i / BW);
                mnx = mnx.min(x);
                mxx = mxx.max(x);
                mny = mny.min(y);
                mxy = mxy.max(y);
            }
        }
        let cw = (mxx - mnx + 1).max(2);
        let chh = (mxy - mny + 1).max(2);
        // 三张图共用同一个归一化尺度（真值当基准）
        let mut vmax = 1e-6f32;
        for img in [&reference, &frame1, &acc] {
            for i in 0..BW * BH {
                if msk[i] {
                    vmax = vmax.max(luma(img[i]));
                }
            }
        }
        let scale = 0.92 / vmax;
        let mut row: Vec<u8> = Vec::new();
        for img in [&reference, &frame1, &acc] {
            let mut rgb = vec![0u8; cw * chh * 3];
            for y in 0..chh {
                for x in 0..cw {
                    let si = (y + mny) * BW + (x + mnx);
                    let v = img[si] * scale;
                    let di = y * cw + x;
                    tonemap(v, 1.0, &mut rgb, di);
                }
            }
            row.extend_from_slice(&rgb);
        }
        let refs: Vec<&[u8]> = (0..3).map(|k| &row[k * cw * chh * 3..(k + 1) * cw * chh * 3]).collect();
        let (_w, _h, line) = depth_contract::png::hstack(cw, chh, &refs, 4, [18, 18, 18]);
        rows.push(line);
        crop_w = cw;
        crop_h = chh;
    }
    let brefs: Vec<&[u8]> = rows.iter().map(|r| r.as_slice()).collect();
    // vstack 的第一个参数是**输出整行的宽**，不是单块宽 —— 第一版传了 crop_w，
    // 结果 3 块拼出来的 3w+8 行被按 w 截断，整张图折成斜条纹。第 57 格才发现。
    let (w, h, img) = depth_contract::png::vstack(crop_w * 3 + 8, &brefs, crop_h, 4, [18, 18, 18]);
    depth_contract::png::write_rgb(&out_dir.join("q54_final.png"), w, h, &img)?;

    std::fs::write(out_dir.join("q54.csv"), csv)?;
    println!("  已写 q54.csv / q54_final.png（每排：真值 | 单帧 | 8 帧）");
    Ok(())
}

fn q55_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::budget as B;

    println!("===== 第五十五格：C1 打包预算 —— 一个 splat 到底几字节 =====");

    // ---------- 1. 每 splat 字节（三种口径） ----------
    let mut csv_size = String::from("sh_deg,coeffs,packed_b,ply_b,gpu_b,ratio\n");
    println!(
        "  {:<4} {:>5} {:>8} {:>8} {:>8} {:>8}",
        "SH", "系数", "落盘B", ".plyB", "显存B", "落盘/ply"
    );
    for deg in 0..4u8 {
        let l = B::Layout::new(deg);
        println!(
            "  {:<4} {:>5} {:>8} {:>8} {:>8} {:>8.3}",
            format!("deg{deg}"),
            l.coeffs(),
            l.packed(),
            l.ply(),
            l.gpu(),
            l.packed_over_ply()
        );
        csv_size.push_str(&format!(
            "{deg},{},{},{},{},{:.3}\n",
            l.coeffs(),
            l.packed(),
            l.ply(),
            l.gpu(),
            l.packed_over_ply()
        ));
    }

    // ---------- 2. 真的压一遍，量量化损失 ----------
    const N: usize = 65536;
    println!("  量化误差（{N} 个街景 splat，16 个方向）：");
    let mut csv_q = String::from("sh_deg,field,p50,p95,max,unit\n");
    for deg in [1u8, 2, 3] {
        let l = B::Layout::new(deg);
        let cloud = B::street_cloud(N, 0x5520, deg);
        let q = B::measure(&cloud, &l, 16);
        println!(
            "    deg{deg}  位置 p50 {:.3} / p95 {:.3} / max {:.3} mm；缩放 max {:.2}%；旋转 p50 {:.2}° p95 {:.2}° max {:.2}°；α max {:.3}；SH 相对 p50 {:.2}% p95 {:.2}%（最坏方向 {:.1}%）；SH 绝对 |Δ| {:.4} / 平均 {:.3}",
            q.pos_p50_mm, q.pos_p95_mm, q.pos_max_mm, q.scale_max_rel_pct, q.rot_p50_deg,
            q.rot_p95_deg, q.rot_max_deg, q.alpha_max, q.sh_p50_rel_pct, q.sh_p95_rel_pct,
            q.sh_max_rel_pct, q.sh_abs_mean, q.sh_mean_rad
        );
        csv_q.push_str(&format!("{deg},pos,{:.3},{:.3},{:.3},mm\n", q.pos_p50_mm, q.pos_p95_mm, q.pos_max_mm));
        csv_q.push_str(&format!("{deg},scale,0,0,{:.2},rel%\n", q.scale_max_rel_pct));
        csv_q.push_str(&format!("{deg},rot,{:.2},{:.2},{:.2},deg\n", q.rot_p50_deg, q.rot_p95_deg, q.rot_max_deg));
        csv_q.push_str(&format!("{deg},alpha,0,0,{:.3},abs\n", q.alpha_max));
        csv_q.push_str(&format!(
            "{deg},sh,{:.2},{:.2},{:.1},rel%\n",
            q.sh_p50_rel_pct, q.sh_p95_rel_pct, q.sh_max_rel_pct
        ));
        csv_q.push_str(&format!(
            "{deg},sh_abs,{:.4},{:.4},{:.3},rad\n",
            q.sh_abs_mean, q.sh_abs_mean, q.sh_mean_rad
        ));

        // 真的写盘：落盘字节数不是算出来的，是量出来的
        if deg == 3 {
            let l3 = B::Layout::new(3);
            let bytes = B::pack(&cloud, &l3);
            std::fs::write(out_dir.join("q55_sh3.bin"), &bytes)?;
            let back = std::fs::read(out_dir.join("q55_sh3.bin"))?;
            let bps = (back.len() - B::HEADER) / N;
            println!(
                "    deg3 落盘实测：{} B / {} splat = {bps} B，回读 {} B（魔数 {}）",
                back.len(),
                N,
                back.len(),
                if &back[..5] == b"VFSP1" { "ok" } else { "坏" }
            );
        }
        if deg == 0 {
            let l0 = B::Layout::new(0);
            let bytes = B::pack(&cloud, &l0);
            std::fs::write(out_dir.join("q55_sh0.bin"), &bytes)?;
        }
    }

    // ---------- 3. 体积/显存账 ----------
    let mut csv_b = String::from("n_m,sh_deg,disk_mb,ply_mb,vram_mb,fits_4gb\n");
    println!(
        "  {:<6} {:<4} {:>9} {:>9} {:>9} {:>8}",
        "splat", "SH", "落盘MB", ".plyMB", "显存MB", "≤4GB?"
    );
    for &nm in &[1.0f32, 2.0, 4.0, 8.0, 20.0] {
        let n = (nm * 1_000_000.0) as usize;
        for deg in [2u8, 3] {
            let l = B::Layout::new(deg);
            let v = B::vram_mb(n, &l, 8160);
            let d = B::disk_mb(n, &l);
            let p = B::ply_mb(n, &l);
            println!(
                "  {:<6.1}M deg{:<2} {:>8.0} {:>9.0} {:>8.0} {:>8}",
                nm,
                deg,
                d,
                p,
                v,
                if v < 4096.0 { "是" } else { "否" }
            );
            csv_b.push_str(&format!(
                "{nm:.0},{deg},{d:.0},{p:.0},{v:.0},{}\n",
                if v < 4096.0 { 1 } else { 0 }
            ));
        }
    }

    // ---------- 4. 采集规模反推 ----------
    const LEN: f32 = 200.0;
    const HW: f32 = 6.0;
    const WALL: f32 = 8.0;
    let area = B::street_area_m2(LEN, HW, WALL);
    let mut csv_s = String::from("radius_m,splats_per_m2,n_m,sh3_disk_mb,sh3_vram_mb,step_m,sides,frames,jpeg_gb\n");
    println!(
        "  200 m 长 × 12 m 宽 × 8 m 墙（表面积 {:.0} m²）：",
        area
    );
    for &r in &[0.010f32, 0.015, 0.020, 0.030] {
        let dens = B::splats_per_m2(r);
        let n = (area * dens) as usize;
        let l = B::Layout::new(3);
        let step = 0.5f32;
        let sides = 2.0f32;
        let frames = (LEN / step * sides).ceil();
        let jpeg = frames * 2.0 / 1024.0;
        println!(
            "    r={:.3} m → {:.0} splat/m² → {:.2} M → 落盘 {:.0} MB / 显存 {:.0} MB；采 {:.0} 帧（step {:.1} m × {} 侧）= {:.1} GB JPEG",
            r,
            dens,
            n as f32 / 1e6,
            B::disk_mb(n, &l),
            B::vram_mb(n, &l, 8160),
            frames,
            step,
            sides as i32,
            jpeg
        );
        csv_s.push_str(&format!(
            "{r:.3},{dens:.0},{:.2},{:.0},{:.0},{step},{sides},{frames},{jpeg:.2}\n",
            n as f32 / 1e6,
            B::disk_mb(n, &l),
            B::vram_mb(n, &l, 8160)
        ));
    }

    // 反向：每张照片摊到多少 splat
    let n20 = (area * B::splats_per_m2(0.020)) as f32;
    let frames = (LEN / 0.5 * 2.0).ceil();
    println!(
        "  一张 4K 照片摊到 {:.0} 个 splat（{:.2} M / {:.0} 帧）—— 一个 splat 约覆盖 {:.0} 像素",
        n20 / frames,
        n20 / 1e6,
        frames,
        3840.0 * 2160.0 / (n20 / frames)
    );

    std::fs::write(out_dir.join("q55_size.csv"), csv_size)?;
    std::fs::write(out_dir.join("q55_quant.csv"), csv_q)?;
    std::fs::write(out_dir.join("q55_budget.csv"), csv_b)?;
    std::fs::write(out_dir.join("q55_shoot.csv"), csv_s)?;
    println!("  已写 q55_size.csv / q55_quant.csv / q55_budget.csv / q55_shoot.csv + q55_sh3.bin");
    Ok(())
}

fn q56_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::shoot as S;

    println!("===== 第五十六格：采集覆盖计算器 —— 步长、抬头、拍多少帧 =====");

    let cam = S::Cam::new(4096, 3072, 24.0);
    let street = S::Street { len: 200.0, half_w: 6.0, wall_h: 8.0 };
    let cam_h = 1.6f32;
    // 拍墙的机位：站在 x=+3.5 拍 −6 那面墙，距离 9.5 m（另一面同理）
    let d = 9.5f32;
    let (fw, fh) = cam.footprint(d);
    let ppm = cam.px_per_m(d);

    println!(
        "  机身 {}×{} + {} mm：水平 FOV {:.2}°、垂直 {:.2}°；在 {:.1} m 处覆盖 {:.2} × {:.2} m，{:.1} px/m",
        cam.w, cam.h, cam.f_mm,
        cam.hfov().to_degrees(), cam.vfov().to_degrees(), d, fw, fh, ppm
    );
    println!(
        "  街 {:.0} m × {:.0} m × {:.0} m：表面积 {:.0} m²（每面墙 {:.0} m²）；一个 r=2 cm 的 splat 摊到 {:.0} px",
        street.len, street.half_w * 2.0, street.wall_h, street.area_m2(), street.wall_area_m2(),
        cam.px_per_splat(d, 0.02)
    );

    // ---------- 1. 步长扫描 ----------
    let mut csv_step = String::from("step_m,overlap_pct,views,frames_pass,frames_2pass,px_per_splat,raw_gb\n");
    println!(
        "  {:<6} {:>7} {:>6} {:>7} {:>8} {:>9} {:>8} {:>7}",
        "步长m", "重叠%", "视数", "每趟帧", "两趟帧", "splat px", "RAW GB", "够用?"
    );
    for &step in &[0.5f32, 1.0, 1.5, 2.0, 2.3, 2.5, 3.0] {
        let ov = S::overlap(step, fw);
        let views = S::views_per_point(step, fw);
        let fp = S::frames_for(street.len, step);
        let f2 = fp * 2;
        let px = cam.px_per_splat(d, 0.02);
        let raw = f2 as f32 * 20.0 / 1024.0; // 20 MB/帧 RAW
        let ok = views >= 6.0 && ov >= 0.70;
        println!(
            "  {:<6.1} {:>6.1}% {:>6.2} {:>7} {:>8} {:>9.0} {:>8.1} {:>7}",
            step, ov * 100.0, views, fp, f2, px, raw, if ok { "是" } else { "否" }
        );
        csv_step.push_str(&format!(
            "{step:.1},{:.1},{views:.2},{fp},{f2},{px:.0},{raw:.1}\n",
            ov * 100.0
        ));
    }

    // ---------- 1b. 基线 ↔ 深度误差（三角化的另一头） ----------
    let f_px = S::f_px(&cam);
    let mut csv_dep = String::from("step_m,baseline_over_z_pct,depth_err_1px_mm,depth_err_0p5px_mm\n");
    println!(
        "  基线 ↔ 深度误差（f_px = {:.0}，z = {:.1} m；1 px 视差误差）：",
        f_px, d
    );
    for &step in &[0.5f32, 1.0, 1.5, 2.0, 2.3, 3.0] {
        let e1 = S::depth_err_m(d, f_px, step, 1.0) * 1000.0;
        let e05 = S::depth_err_m(d, f_px, step, 0.5) * 1000.0;
        println!(
            "    步长 {:.1} m（基线/距离 {:.0}%）→ σz {:.1} mm（1 px）/ {:.1} mm（0.5 px）",
            step, step / d * 100.0, e1, e05
        );
        csv_dep.push_str(&format!("{step:.1},{:.0},{e1:.1},{e05:.1}\n", step / d * 100.0));
    }

    // ---------- 2. 抬头角 ----------
    let pitch_need = S::pitch_for_wall(cam_h, street.wall_h, d);
    let mut csv_pitch = String::from("pitch_deg,cover_top_m,blind_top_m\n");
    println!("  抬头角（墙 0–{:.0} m、机高 {:.1} m、距离 {:.1} m；对准墙心要 {:.2}°）：", street.wall_h, cam_h, d, pitch_need);
    for &p in &[0.0f32, 8.0, 10.0, 12.0, 15.0, 20.0] {
        let top = S::cover_top(&cam, cam_h, d, p);
        let blind = (street.wall_h - top).max(0.0);
        println!("    pitch {:>4.0}° → 画面上沿到墙高 {:>5.2} m，盲顶 {:>4.2} m", p, top, blind);
        csv_pitch.push_str(&format!("{p:.0},{top:.2},{blind:.2}\n"));
    }

    // ---------- 3. 遮挡（停着的车） ----------
    let mut csv_sh = String::from("car_h,shadow_h,area_per_car_m2,area_20cars_m2,pct_of_wall\n");
    println!("  遮挡：车长 4.5 m，停得离墙 gap 米时墙根被挡到多高：");
    for &(car_h, gap) in &[(1.5f32, 1.0f32), (1.5, 2.0), (2.2, 1.0)] {
        let sh = S::car_shadow_h(cam_h, car_h, d, gap);
        let per = sh * 4.5;
        let twenty = per * 20.0;
        let pct = twenty / street.wall_area_m2() * 100.0;
        println!(
            "    车高 {:.1} m / 离墙 {:.1} m → 挡住 0–{:.2} m，每车 {:.1} m²，20 辆 {:.0} m² = 墙面的 {:.1}%",
            car_h, gap, sh, per, twenty, pct
        );
        csv_sh.push_str(&format!("{car_h:.1},{sh:.2},{per:.1},{twenty:.0},{pct:.1}\n"));
    }

    // ---------- 4. 拖影 ----------
    let mut csv_bl = String::from("exposure,speed_mps,blur_px\n");
    println!("  拖影（走 1.2 m/s，{:.0} px/m）：", ppm);
    for &e in &[60.0f32, 250.0, 500.0, 1000.0] {
        let b1 = S::blur_px(1.2, 1.0 / e, ppm);
        let b2 = S::blur_px(1.6, 1.0 / e, ppm);
        println!("    1/{:<4.0} s → {:.2} px（1.2 m/s）/ {:.2} px（1.6 m/s）", e, b1, b2);
        csv_bl.push_str(&format!("1/{e:.0},1.2,{b1:.2}\n"));
        csv_bl.push_str(&format!("1/{e:.0},1.6,{b2:.2}\n"));
    }

    // ---------- 5. 推荐 ----------
    let step_rec = fw / 6.0; // 视数 ≥ 6
    let fp = S::frames_for(street.len, step_rec);
    let total = fp * 2 + S::frames_for(street.len, 2.0);
    let raw = total as f32 * 20.0 / 1024.0;
    println!(
        "  推荐：步长 {:.2} m（视数 6.0、重叠 {:.1}%）→ 每面墙 {} 帧，两面 {} 帧，中轴 2 m 步长再加 {} 帧 = **{} 帧**；RAW {:.1} GB",
        step_rec,
        S::overlap(step_rec, fw) * 100.0,
        fp,
        fp * 2,
        S::frames_for(street.len, 2.0),
        total,
        raw
    );

    std::fs::write(out_dir.join("q56_depth.csv"), csv_dep)?;
    std::fs::write(out_dir.join("q56_step.csv"), csv_step)?;
    std::fs::write(out_dir.join("q56_pitch.csv"), csv_pitch)?;
    std::fs::write(out_dir.join("q56_shadow.csv"), csv_sh)?;
    std::fs::write(out_dir.join("q56_blur.csv"), csv_bl)?;
    println!("  已写 q56_step / q56_depth / q56_pitch / q56_shadow / q56_blur 五个 csv");
    Ok(())
}

fn q57_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::budget as B;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::splat as SP;

    println!("===== 第五十七格：解包 + CPU 光栅器 —— 8 bit 的包画出来差多少 =====");

    const N: usize = 16384;
    const W: usize = 640;
    const H: usize = 480;
    let cloud = B::wall_cloud(N, 0x5720, 3);
    let layout = B::Layout::new(3);
    let bytes = B::pack(&cloud, &layout);
    let unpacked = B::unpack(&bytes, &layout).expect("解包失败");

    let view = SP::View::new(W, H, V3::new(0.0, 0.0, 0.0), V3::new(0.0, 0.0, 1.0), V3::new(0.0, 1.0, 0.0), 60.0);
    let a = SP::render(&cloud, &view, 2);
    let b = SP::render(&unpacked, &view, 2);

    let (psnr, maxd, mae) = SP::psnr(&a, &b, 0.02);
    {
        println!("    ASCII 亮度图（16×12 块平均，f32 那一张）：");
        for by in 0..12 {
            let mut line = String::new();
            for bx in 0..16 {
                let mut acc = 0.0f32;
                let mut cnt = 0usize;
                for yy in 0..H / 12 {
                    for xx in 0..W / 16 {
                        let i = (by * (H / 12) + yy) * W + bx * (W / 16) + xx;
                        acc += (a.rgb[i * 3] + a.rgb[i * 3 + 1] + a.rgb[i * 3 + 2]) / 3.0;
                        cnt += 1;
                    }
                }
                let v = acc / cnt as f32;
                line.push(if v < 0.08 { '.' } else if v < 0.25 { ':' } else if v < 0.45 { 'o' } else if v < 0.7 { 'O' } else { '#' });
            }
            println!("      {line}");
        }
    }
    println!(
        "    进光栅 {} / {} 个 splat，平均半径 {:.1} px，包围盒 x {:.0}..{:.0} y {:.0}..{:.0}，覆盖 {} px / max cov {:.2}",
        a.n, N, a.rad_mean, a.bbox.0, a.bbox.1, a.bbox.2, a.bbox.3,
        a.cov.iter().filter(|c| **c > 0.02).count(),
        a.cov.iter().fold(0.0f32, |m, c| m.max(*c))
    );
    let mut cov_px = 0usize;
    let mut over = 0usize;
    for i in 0..W * H {
        if a.cov[i] > 0.02 || b.cov[i] > 0.02 {
            cov_px += 1;
            let mut dmax = 0.0f32;
            for ch in 0..3 {
                dmax = dmax.max((a.rgb[i * 3 + ch] - b.rgb[i * 3 + ch]).abs());
            }
            if dmax > 1.0 / 255.0 {
                over += 1;
            }
        }
    }
    println!(
        "  8 bit vs f32：PSNR {psnr:.2} dB，最大通道差 {maxd:.4}，平均 |Δ| {mae:.4}；覆盖 {cov_px} px，其中 {over} px（{:.2}%）超过 1/255",
        over as f32 / cov_px.max(1) as f32 * 100.0
    );

    let mut csv = String::from("kind,sh_bands,psnr_db,max_diff,mae,over_1_255_pct\n");
    csv.push_str(&format!(
        "quant,2,{psnr:.2},{maxd:.4},{mae:.4},{:.2}\n",
        over as f32 / cov_px.max(1) as f32 * 100.0
    ));

    // 阶数消融：同一份 f32 点云，只改用了几个基
    println!("  阶数消融（相对 l≤2 全开）：");
    for bands in [0u8, 1] {
        let r = SP::render(&cloud, &view, bands);
        let (p2, m2, a2) = SP::psnr(&a, &r, 0.02);
        println!("    只用 l≤{bands} → PSNR {p2:.2} dB，最大差 {m2:.4}，平均 |Δ| {a2:.4}");
        csv.push_str(&format!("band{bands},{bands},{p2:.2},{m2:.4},{a2:.4},0.00\n"));
    }

    // 出图：上排 = f32 | 8bit | 差×16；下排 = l0 | l1 | l2（都 2×2 降采样，原图太大）
    let (w2, h2) = (W / 2, H / 2);
    let mut panel = |rgb_src: &[f32]| -> Vec<u8> {
        let mut out = vec![0u8; w2 * h2 * 3];
        for y in 0..h2 {
            for x in 0..w2 {
                for ch in 0..3 {
                    let mut acc = 0.0f32;
                    for dy in 0..2 {
                        for dx in 0..2 {
                            let i = (y * 2 + dy) * W + (x * 2 + dx);
                            acc += rgb_src[i * 3 + ch];
                        }
                    }
                    out[(y * w2 + x) * 3 + ch] = (acc / 4.0 * 255.0).clamp(0.0, 255.0) as u8;
                }
            }
        }
        out
    };
    let pa = panel(&a.rgb);
    let pb = panel(&b.rgb);
    let mut diff_full = vec![0.0f32; W * H * 3];
    for i in 0..W * H {
        let mut dmax = 0.0f32;
        for ch in 0..3 {
            dmax = dmax.max((a.rgb[i * 3 + ch] - b.rgb[i * 3 + ch]).abs());
        }
        let v = (dmax * 16.0).min(1.0);
        diff_full[i * 3] = v;
        diff_full[i * 3 + 1] = v;
        diff_full[i * 3 + 2] = v;
    }
    let pd = panel(&diff_full);
    let r1: Vec<&[u8]> = vec![&pa, &pb, &pd];
    let (_w, _h, line1) = depth_contract::png::hstack(w2, h2, &r1, 4, [18, 18, 18]);

    let mut row2: Vec<u8> = Vec::new();
    for bands in [0u8, 1, 2] {
        let r = SP::render(&cloud, &view, bands);
        row2.extend_from_slice(&panel(&r.rgb));
    }
    let r2: Vec<&[u8]> = (0..3).map(|k| &row2[k * w2 * h2 * 3..(k + 1) * w2 * h2 * 3]).collect();
    let (_w2, _h2, line2) = depth_contract::png::hstack(w2, h2, &r2, 4, [18, 18, 18]);
    let rows: Vec<&[u8]> = vec![line1.as_slice(), line2.as_slice()];
    let (pw, ph, img) = depth_contract::png::vstack(w2 * 3 + 8, &rows, h2, 4, [18, 18, 18]);
    depth_contract::png::write_rgb(&out_dir.join("q57_render.png"), pw, ph, &img)?;

    std::fs::write(out_dir.join("q57.csv"), csv)?;
    println!("  已写 q57.csv / q57_render.png（上排 f32|8bit|差×16，下排 l0|l1|l2）");
    Ok(())
}

fn q58_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::math::Vec3 as V3;
    use depth_contract::splat as SP;
    use std::time::Instant;

    println!("===== 第五十八格：真 EWA + l=3 + 剔除 —— 各向同性近似到底亏多少 =====");

    const N: usize = 16384;
    const W: usize = 640;
    const H: usize = 480;
    const SS: usize = 4;

    let cloud = SP::wall_cloud_hi(N, 0x5820);
    let view = SP::View::new(W, H, V3::new(0.0, 0.0, 0.0), V3::new(0.0, 0.0, 1.0), V3::new(0.0, 1.0, 0.0), 60.0);

    // 参照：同一模型 4× 超采样再盒式降采样（"眼睛积分"的那张）
    let t0 = Instant::now();
    let big = SP::View::new(W * SS, H * SS, view.eye, view.fwd, view.up, view.fov_y_deg);
    let hi = SP::render_ewa(&cloud, &big, 2, true);
    let t_ref = t0.elapsed().as_secs_f32();
    let reference = SP::box_down(&hi, W * SS, H * SS, SS);

    let iso = SP::render(&cloud, &view, 2);
    let ewa = SP::render_ewa(&cloud, &view, 2, false);
    let ewa_c = SP::render_ewa(&cloud, &view, 2, true);

    let (p_iso, m_iso, a_iso) = SP::psnr(&iso, &reference, 0.02);
    let (p_ewa, m_ewa, a_ewa) = SP::psnr(&ewa, &reference, 0.02);
    let (p_cull, m_cull, a_cull) = SP::psnr(&ewa, &ewa_c, 0.02);

    // 对各向同性更公平的一版：半径取"最大轴"而不是三轴平均
    let mut cmax = depth_contract::budget::Cloud {
        pos: cloud.pos.clone(),
        scale: cloud.scale.clone(),
        rot: cloud.rot.clone(),
        alpha: cloud.alpha.clone(),
        sh: cloud.sh.clone(),
        sh_deg: cloud.sh_deg,
    };
    for s in cmax.scale.iter_mut() {
        let m = s[0].max(s[1]).max(s[2]);
        *s = [m, m, m];
    }
    let iso_max = SP::render(&cmax, &view, 2);
    let (p_imax, m_imax, a_imax) = SP::psnr(&iso_max, &reference, 0.02);

    println!("  参照 {W}×{H} 的 {SS}× 超采样，耗时 {t_ref:.2} s；墙 12×8 m，z=9 m，{N} 点（带 l=3）");
    println!("  各向同性 vs 参照：PSNR {p_iso:.2} dB，最大差 {m_iso:.4}，平均 |Δ| {a_iso:.4}");
    println!("  真 EWA   vs 参照：PSNR {p_ewa:.2} dB，最大差 {m_ewa:.4}，平均 |Δ| {a_ewa:.4}");
    println!("  各向同性(最大轴) vs 参照：PSNR {p_imax:.2} dB，最大差 {m_imax:.4}，平均 |Δ| {a_imax:.4}");
    println!("  EWA 剔除 vs 不剔除：PSNR {p_cull:.2} dB（剔除丢 {} 颗）", cloud.len() - ewa_c.n);
    println!("  进光栅：iso {} / ewa {} / ewa+cull {}（共 {}）", iso.n, ewa.n, ewa_c.n, cloud.len());

    let mut csv = String::from("kind,psnr_db,max_diff,mae,extra\n");
    csv.push_str(&format!("iso_vs_ref,{p_iso:.2},{m_iso:.4},{a_iso:.4},radius_mean={:.2}\n", iso.rad_mean));
    csv.push_str(&format!("ewa_vs_ref,{p_ewa:.2},{m_ewa:.4},{a_ewa:.4},radius_mean={:.2}\n", ewa.rad_mean));
    csv.push_str(&format!("iso_max_vs_ref,{p_imax:.2},{m_imax:.4},{a_imax:.4},radius=max_axis\n"));
    csv.push_str(&format!("ewa_cull_vs_ewa,{p_cull:.2},{m_cull:.4},{a_cull:.4},kept={}\n", ewa_c.n));
    csv.push_str(&format!("ref_cost_s,{t_ref:.2},0.00,0.00,ss={SS}\n"));

    // 阶数消融（都在 EWA 下）
    let full3 = SP::render_ewa(&cloud, &view, 3, true);
    println!("  阶数消融（EWA，相对 l≤3 全开）：");
    for bands in [0u8, 1, 2] {
        let r = SP::render_ewa(&cloud, &view, bands, true);
        let (p, mx, ma) = SP::psnr(&full3, &r, 0.02);
        println!("    只用 l≤{bands} → PSNR {p:.2} dB，最大差 {mx:.4}，平均 |Δ| {ma:.4}");
        csv.push_str(&format!("band{bands}_vs_band3,{p:.2},{mx:.4},{ma:.4},bands={bands}\n"));
    }

    // 剔除的收益（64k 点，三臂各跑一遍）
    let big_cloud = SP::wall_cloud_hi(65536, 0x5821);
    println!("  续：64k 点 @ {W}×{H} 的三臂耗时");
    let mut ts = Vec::new();
    for (name, cull) in [("iso", None), ("ewa", Some(false)), ("ewa_cull", Some(true))] {
        let t0 = Instant::now();
        let _r = match cull {
            None => SP::render(&big_cloud, &view, 2),
            Some(cu) => SP::render_ewa(&big_cloud, &view, 2, cu),
        };
        let dt = t0.elapsed().as_secs_f32();
        ts.push((name, dt));
        println!("    {name}  {dt:.2} s");
    }
    let base = ts[0].1;
    for (name, dt) in &ts {
        csv.push_str(&format!("time_{name},{dt:.3},0.00,0.00,speedup={:.2}x\n", base / dt));
    }

    // 出图
    let (w2, h2) = (W / 2, H / 2);
    let mut panel = |src: &[f32], mul: f32| -> Vec<u8> {
        let mut out = vec![0u8; w2 * h2 * 3];
        for y in 0..h2 {
            for x in 0..w2 {
                for ch in 0..3 {
                    let mut acc = 0.0f32;
                    for dy in 0..2 {
                        for dx in 0..2 {
                            let i = (y * 2 + dy) * W + (x * 2 + dx);
                            acc += src[i * 3 + ch];
                        }
                    }
                    out[(y * w2 + x) * 3 + ch] = (acc / 4.0 * mul * 255.0).clamp(0.0, 255.0) as u8;
                }
            }
        }
        out
    };
    let mut d_iso = vec![0.0f32; W * H * 3];
    let mut d_ewa = vec![0.0f32; W * H * 3];
    let mut d_b2 = vec![0.0f32; W * H * 3];
    let b2 = SP::render_ewa(&cloud, &view, 2, true);
    for i in 0..W * H {
        for ch in 0..3 {
            d_iso[i * 3 + ch] = (iso.rgb[i * 3 + ch] - reference.rgb[i * 3 + ch]).abs();
            d_ewa[i * 3 + ch] = (ewa.rgb[i * 3 + ch] - reference.rgb[i * 3 + ch]).abs();
            d_b2[i * 3 + ch] = (b2.rgb[i * 3 + ch] - full3.rgb[i * 3 + ch]).abs();
        }
    }
    let p_ref = panel(&reference.rgb, 1.0);
    let p_iso = panel(&iso.rgb, 1.0);
    let p_ewa = panel(&ewa.rgb, 1.0);
    let p_di = panel(&d_iso, 8.0);
    let p_de = panel(&d_ewa, 8.0);
    let p_db = panel(&d_b2, 8.0);
    let r1: Vec<&[u8]> = vec![&p_ref, &p_iso, &p_ewa];
    let (_w, _h, line1) = depth_contract::png::hstack(w2, h2, &r1, 4, [18, 18, 18]);
    let r2: Vec<&[u8]> = vec![&p_di, &p_de, &p_db];
    let (_w2, _h2, line2) = depth_contract::png::hstack(w2, h2, &r2, 4, [18, 18, 18]);
    let rows: Vec<&[u8]> = vec![line1.as_slice(), line2.as_slice()];
    let (pw, ph, img) = depth_contract::png::vstack(w2 * 3 + 8, &rows, h2, 4, [18, 18, 18]);
    depth_contract::png::write_rgb(&out_dir.join("q58_render.png"), pw, ph, &img)?;

    std::fs::write(out_dir.join("q58.csv"), csv)?;
    println!("  已写 q58.csv / q58_render.png（上排 参照|各向同性|真 EWA，下排 前两者对参照的差×8|l≤2−l≤3×8）");
    Ok(())
}

fn q59_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::budget as B;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::splat as SP;
    use depth_contract::train::Train;
    use std::time::Instant;

    println!("===== 第五十九格：训练的最小闭环 —— 随机初始化能不能把 PSNR 拉回来 =====");

    const N: usize = 4096;
    const W: usize = 320;
    const H: usize = 240;
    const MAX_IT: usize = 2000;

    // 真值的 splat 放大到 ~0.14 m：否则 320×240 上每颗只有 1.15 px，
    // 目标图变成"黑底 + 小点"，优化器会走"把 splat 飞近相机填满黑底"的退化解（第一版就是这样）。
    let mut gt = SP::wall_cloud_hi(N, 0x5920);
    for s in gt.scale.iter_mut() {
        *s = [0.14, 0.14, 0.06];
    }
    // 同深度（全 z=9）下"谁在前"是没有定义的：训练用的前向和出图用的 render_ewa
    // 在并列时会取不同的遍历方向，图上差 0.26 —— 第一版就是这么被卡在 18 dB 的。
    // 给 z 加 1 mm 的确定性坡度，让排序唯一。
    for i in 0..N {
        gt.pos[i][2] = 9.0 + 0.001 * (i as f32) / (N as f32);
    }

    // 8 个训练位姿 + 1 个 held-out（都朝墙，z≈9）
    let poses: [(f32, f32, f32); 8] = [
        (-4.0, -0.3, 1.0),
        (-3.2, 0.4, 1.5),
        (-2.1, -0.6, 1.0),
        (-0.6, 0.3, 1.2),
        (1.0, -0.4, 1.0),
        (2.4, 0.5, 1.3),
        (3.4, -0.2, 1.1),
        (4.1, 0.6, 1.4),
    ];
    let held = (3.0, 1.1, 0.55);
    let mk = |(ex, ey, ez): (f32, f32, f32)| {
        let eye = V3::new(ex, ey, ez);
        let aim = V3::new(ex * 0.55, ey * 0.35, 9.0);
        let fwd = (aim - eye).normalize();
        SP::View::new(W, H, eye, fwd, V3::new(0.0, 1.0, 0.0), 60.0)
    };
    let views: Vec<SP::View> = poses.iter().map(|p| mk(*p)).collect();
    let held_view = mk(held);
    // 目标图 = 真值点云的 l≤0（干净、可控；训练只学 l=0 的颜色）
    let targets: Vec<SP::Render> = views.iter().map(|v| SP::render_ewa(&gt, v, 0, true)).collect();
    let held_target = SP::render_ewa(&gt, &held_view, 0, true);

    // 初始化：位置在墙前随机撒（不在平面上），scale/rot 沿用真值分布，颜色中性、α=0.5
    let mut rng = depth_contract::gi::Rng(0x5921);
    // 初始化沿用真值的 scale/rot（3DGS 里这两项来自 SfM 点云的形状，不是随机），
    // 只把位置打散、颜色归中性、α 归 0.5。第一版这里错用了 wall_cloud 的原尺度（小 3 倍）。
    let mut init = gt.clone();
    for i in 0..N {
        init.pos[i] = [
            -6.0 + 12.0 * rng.next(),
            -4.0 + 8.0 * rng.next(),
            8.4 + 1.2 * rng.next(),
        ];
        init.alpha[i] = 0.5;
        for k in 0..48 {
            init.sh[i][k] = 0.0;
        }
    }

    let mut tr = Train::new(init);
    tr.lr_pos = 0.003;
    tr.lr_dc = 0.03;
    tr.lr_alpha = 0.02;
    let mut csv = String::from("kind,iter,psnr_train,psnr_held,sec_per_iter,note\n");

    let eval = |tr: &mut Train| -> (f32, f32) {
        let mut s = 0.0f32;
        for k in 0..views.len() {
            let r = tr.render(&views[k]);
            s += SP::psnr(&r, &targets[k], 0.02).0;
        }
        let rh = tr.render(&held_view);
        (s / views.len() as f32, SP::psnr(&rh, &held_target, 0.02).0)
    };

    println!("  {N} 点 / {W}×{H} / 8 训练位姿 + 1 held-out / 训 pos(3)+alpha(1)+dc(3)，Adam");
    let ckpts = [0usize, 5, 10, 25, 50, 100, 200, 400, 600, 1200, 2000];
    let mut last = (0.0f32, 0.0f32);
    let mut best = (0.0f32, 0usize);
    let mut best_cloud: Option<B::Cloud> = None;
    let t_all = Instant::now();
    let mut iter_sec = vec![0.0f32; MAX_IT];
    for it in 0..=MAX_IT {
        if ckpts.contains(&it) {
            let (p, ph) = eval(&mut tr);
            let l1 = tr.loss(&views[0], &targets[0]);
            let avg = if it > 0 { iter_sec[..it].iter().sum::<f32>() / it as f32 } else { 0.0 };
            println!("    iter {it:>3}：训练集 {p:.2} dB / held-out {ph:.2} dB / L1 {l1:.4}（{avg:.3} s/iter）");
            csv.push_str(&format!("train,{it},{p:.2},{ph:.2},{avg:.4},ckpt\n"));
            last = (p, ph);
            if p > best.0 {
                best = (p, it);
                best_cloud = Some(tr.cloud.clone());
            }
        }
        if it == MAX_IT {
            break;
        }
        let k = it % views.len();
        let t0 = Instant::now();
        tr.step(&views[k], &targets[k]);
        iter_sec[it] = t0.elapsed().as_secs_f32();
    }
    let total = t_all.elapsed().as_secs_f32();
    tr.sync();
    println!("  总耗时 {total:.1} s（含 8 次评估），最后一次训练集 {:.2} dB / held-out {:.2} dB", last.0, last.1);

    let best_cloud = best_cloud.expect("没跑过评估");
    println!("  峰值：iter {} 训练集 {:.2} dB（留这一份做端到端，不取最后一步）", best.1, best.0);
    // 端到端：峰值点云走 pack(l=0, 20 B) → unpack → 出图
    let layout = B::Layout::new(0);
    let bytes = B::pack(&best_cloud, &layout);
    let un = B::unpack(&bytes, &layout).expect("解包失败");
    let mut s = 0.0f32;
    for k in 0..views.len() {
        let r = SP::render_ewa(&un, &views[k], 0, true);
        s += SP::psnr(&r, &targets[k], 0.02).0;
    }
    let p_e2e = s / views.len() as f32;
    println!("  端到端（训练点云 → {} B/splat 打包 → 解包 → 出图）：{p_e2e:.2} dB", layout.packed());

    // 对照：真值点云走同一条链，看量化本身吃多少
    let gbytes = B::pack(&gt, &layout);
    let gun = B::unpack(&gbytes, &layout).expect("解包失败");
    let mut s2 = 0.0f32;
    for k in 0..views.len() {
        let r = SP::render_ewa(&gun, &views[k], 0, true);
        s2 += SP::psnr(&r, &targets[k], 0.02).0;
    }
    let p_gt = s2 / views.len() as f32;
    println!("  对照（真值点云同样打包/解包/出图）：{p_gt:.2} dB（这是量化的地板，不是训练的上限）");
    csv.push_str(&format!("end2end,{},{p_e2e:.2},{:.2},0.0000,layout=l0_{}B\n", best.1, last.1, layout.packed()));
    csv.push_str(&format!("gt_quant,0,{p_gt:.2},0.00,0.0000,same_chain\n"));

    // 出图：init | trained | target，下排是前两张对 target 的差×8
    let (w2, h2) = (W / 2, H / 2);
    let mut rng2 = depth_contract::gi::Rng(0x5921);
    let mut init2 = gt.clone();
    for i in 0..N {
        init2.pos[i] = [
            -6.0 + 12.0 * rng2.next(),
            -4.0 + 8.0 * rng2.next(),
            8.4 + 1.2 * rng2.next(),
        ];
        init2.alpha[i] = 0.5;
        for k in 0..48 {
            init2.sh[i][k] = 0.0;
        }
    }
    let img_init = SP::render_ewa(&init2, &views[3], 0, true);
    let img_tr = SP::render_ewa(&best_cloud, &views[3], 0, true);
    let img_tg = SP::render_ewa(&gt, &views[3], 0, true);
    let mut panel = |src: &[f32], mul: f32| -> Vec<u8> {
        let mut out = vec![0u8; w2 * h2 * 3];
        for y in 0..h2 {
            for x in 0..w2 {
                for ch in 0..3 {
                    let mut acc = 0.0f32;
                    for dy in 0..2 {
                        for dx in 0..2 {
                            let i = (y * 2 + dy) * W + (x * 2 + dx);
                            acc += src[i * 3 + ch];
                        }
                    }
                    out[(y * w2 + x) * 3 + ch] = (acc / 4.0 * mul * 255.0).clamp(0.0, 255.0) as u8;
                }
            }
        }
        out
    };
    let mut di = vec![0.0f32; W * H * 3];
    let mut dt = vec![0.0f32; W * H * 3];
    for i in 0..W * H {
        for ch in 0..3 {
            di[i * 3 + ch] = (img_init.rgb[i * 3 + ch] - img_tg.rgb[i * 3 + ch]).abs();
            dt[i * 3 + ch] = (img_tr.rgb[i * 3 + ch] - img_tg.rgb[i * 3 + ch]).abs();
        }
    }
    let p1 = panel(&img_init.rgb, 1.0);
    let p2 = panel(&img_tr.rgb, 1.0);
    let p3 = panel(&img_tg.rgb, 1.0);
    let p4 = panel(&di, 8.0);
    let p5 = panel(&dt, 8.0);
    let p6 = panel(&img_tg.rgb, 1.0);
    let r1: Vec<&[u8]> = vec![&p1, &p2, &p3];
    let (_w, _h, line1) = depth_contract::png::hstack(w2, h2, &r1, 4, [18, 18, 18]);
    let r2: Vec<&[u8]> = vec![&p4, &p5, &p6];
    let (_w2, _h2, line2) = depth_contract::png::hstack(w2, h2, &r2, 4, [18, 18, 18]);
    let rows: Vec<&[u8]> = vec![line1.as_slice(), line2.as_slice()];
    let (pw, ph, img) = depth_contract::png::vstack(w2 * 3 + 8, &rows, h2, 4, [18, 18, 18]);
    depth_contract::png::write_rgb(&out_dir.join("q59_render.png"), pw, ph, &img)?;

    std::fs::write(out_dir.join("q59.csv"), csv)?;
    println!("  已写 q59.csv / q59_render.png（上排 初始化|训练后|目标，下排 前两者的差×8|目标）");
    Ok(())
}

fn q61_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::budget as B;
    use depth_contract::gi::Rng;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::splat as SP;
    use depth_contract::train::{prune_alpha, split_selected, Train};
    use std::time::Instant;

    println!("===== 第六十一格：densify / prune —— 点数从 4096 长到 16384 值不值 =====");

    const W: usize = 320;
    const H: usize = 240;
    const N0: usize = 4096;
    const STEPS: usize = 300;

    let mk_gt = |n: usize, seed: u32| -> B::Cloud {
        let mut c = SP::wall_cloud_hi(n, seed);
        for s in c.scale.iter_mut() {
            *s = [0.14, 0.14, 0.06];
        }
        for i in 0..n {
            c.pos[i][2] = 9.0 + 0.001 * (i as f32) / (n as f32);
        }
        c
    };
    let gt = mk_gt(N0, 0x6120);
    let poses: [(f32, f32, f32); 8] = [
        (-4.0, -0.3, 1.0),
        (-3.2, 0.4, 1.5),
        (-2.1, -0.6, 1.0),
        (-0.6, 0.3, 1.2),
        (1.0, -0.4, 1.0),
        (2.4, 0.5, 1.3),
        (3.4, -0.2, 1.1),
        (4.1, 0.6, 1.4),
    ];
    let mk = |(ex, ey, ez): (f32, f32, f32)| {
        let eye = V3::new(ex, ey, ez);
        let aim = V3::new(ex * 0.55, ey * 0.35, 9.0);
        SP::View::new(W, H, eye, (aim - eye).normalize(), V3::new(0.0, 1.0, 0.0), 60.0)
    };
    let views: Vec<SP::View> = poses.iter().map(|p| mk(*p)).collect();
    let targets: Vec<SP::Render> = views.iter().map(|v| SP::render_ewa(&gt, v, 0, true)).collect();
    let avg = |c: &B::Cloud| -> f32 {
        let mut s = 0.0f32;
        for k in 0..views.len() {
            s += SP::psnr(&SP::render_ewa(c, &views[k], 0, true), &targets[k], 0.02).0;
        }
        s / views.len() as f32
    };
    let mk_init = |n: usize, seed: u32| -> B::Cloud {
        let mut c = mk_gt(n, seed);
        let mut rng = Rng(seed ^ 0x9e37_79b9);
        for i in 0..n {
            c.pos[i] = [
                -6.0 + 12.0 * rng.next(),
                -4.0 + 8.0 * rng.next(),
                8.4 + 1.2 * rng.next(),
            ];
            c.alpha[i] = 0.5;
            for k in 0..48 {
                c.sh[i][k] = 0.0;
            }
        }
        c
    };

    // 学习率沿用第 59 格调好的那组（默认 0.02 的 lr_pos 会过冲，A 臂第一次跑出 28.04 就是这个原因）
    let mk_train = |c: B::Cloud| -> Train {
        let mut tr = Train::new(c);
        tr.lr_pos = 0.003;
        tr.lr_dc = 0.03;
        tr.lr_alpha = 0.02;
        tr
    };

    let mut csv = String::from("arm,step,count,psnr,sec\n");

    let t0 = Instant::now();
    let mut ca = mk_init(N0, 0x6121);
    {
        let mut tr = mk_train(ca);
        for it in 0..STEPS {
            tr.step(&views[it % 8], &targets[it % 8]);
        }
        ca = tr.cloud.clone();
    }
    let pa = avg(&ca);
    let sa = t0.elapsed().as_secs_f32();
    println!("  A 静态 4096：{pa:.2} dB（{sa:.1} s）");
    csv.push_str(&format!("static4096,{STEPS},{},{pa:.2},{sa:.1}\n", ca.len()));

    let t1 = Instant::now();
    let mut cb = mk_init(16384, 0x6122);
    {
        let mut tr = mk_train(cb);
        for it in 0..STEPS {
            tr.step(&views[it % 8], &targets[it % 8]);
        }
        cb = tr.cloud.clone();
    }
    let pb = avg(&cb);
    let sb = t1.elapsed().as_secs_f32();
    println!("  B 静态 16384：{pb:.2} dB（{sb:.1} s）");
    csv.push_str(&format!("static16384,{STEPS},{},{pb:.2},{sb:.1}\n", cb.len()));

    // ── C0. 上限：16384 颗真值渲染 vs 4096 颗目标 —— 这是"同样一面墙"的采样差，
    //        它回答"16k 的点云最多能到多少"（不是 0，因为目标图本身只有 4096 颗）
    {
        let gt_hi = mk_gt(16384, 0x6126);
        let mut ch = 0.0f32;
        for k in 0..8 {
            let r = SP::render_ewa(&gt_hi, &views[k], 0, true);
            ch += SP::psnr(&r, &targets[k], 0.02).0;
        }
        let pc = ch / 8.0;
        println!("  C0 上限（16k 真值渲染 vs 4k 目标）：{pc:.2} dB");
        csv.push_str(&format!("ceiling,0,16384,{pc:.2},0.0\n"));
    }

    let plan: [(usize, usize); 4] = [(60, 6144), (120, 9216), (180, 13824), (240, 16384)];
    let mut c_final = cb.clone();
    for by_grad in [true, false] {
        let mut tr = mk_train(mk_init(N0, 0x6123));
        let t2 = Instant::now();
        let mut done = 0usize;
        for (ev, (at, target_n)) in plan.iter().enumerate() {
            while done < *at {
                tr.step(&views[done % 8], &targets[done % 8]);
                done += 1;
            }
            let mut g = vec![0.0f32; tr.cloud.len()];
            for k in 0..8 {
                let gk = tr.pos_grads(&views[k], &targets[k]);
                for i in 0..g.len() {
                    g[i] += gk[i] / 8.0;
                }
            }
            let need = target_n.saturating_sub(tr.cloud.len());
            let mut order: Vec<usize> = (0..tr.cloud.len()).collect();
            if by_grad {
                order.sort_by(|&a, &b| g[b].partial_cmp(&g[a]).unwrap_or(std::cmp::Ordering::Equal));
            } else {
                let mut rng = Rng(0x6124 + ev as u32);
                for i in (1..order.len()).rev() {
                    let j = (rng.next() * (i as f32 + 1.0)) as usize % (i + 1);
                    order.swap(i, j);
                }
            }
            let sel: Vec<usize> = order.into_iter().take(need.min(tr.cloud.len())).collect();
            let mut nc = split_selected(&tr.cloud, &sel);
            nc = prune_alpha(&nc, 0.02);
            let before = g.len();
            let kept = nc.len();
            tr = mk_train(nc);
            let p = avg(&tr.cloud);
            let tag = if by_grad { "grad" } else { "rand" };
            println!("  {tag} 第 {at} 步：{before} → {kept} 颗，{p:.2} dB");
            csv.push_str(&format!("{tag},{at},{kept},{p:.2},{:.1}\n", t2.elapsed().as_secs_f32()));
        }
        while done < STEPS {
            tr.step(&views[done % 8], &targets[done % 8]);
            done += 1;
        }
        let p = avg(&tr.cloud);
        let s = t2.elapsed().as_secs_f32();
        let cnt = tr.cloud.len();
        println!("  {} 终态：{cnt} 颗，{p:.2} dB（{s:.1} s）", if by_grad { "C 梯度 densify" } else { "D 随机 densify" });
        csv.push_str(&format!("{},{STEPS},{cnt},{p:.2},{s:.1}\n", if by_grad { "grad" } else { "rand" }));
        if by_grad {
            c_final = tr.cloud.clone();
        }
    }

    // ── B2. 静态 16384 给 4 倍步数（1200）：把"点数上限"和"训练不够"分开
    let t3 = Instant::now();
    let mut cb2 = mk_init(16384, 0x6125);
    {
        let mut tr = mk_train(cb2);
        for it in 0..1200 {
            tr.step(&views[it % 8], &targets[it % 8]);
        }
        cb2 = tr.cloud.clone();
    }
    let pb2 = avg(&cb2);
    let sb2 = t3.elapsed().as_secs_f32();
    println!("  B2 静态 16384 × 1200 步：{pb2:.2} dB（{sb2:.1} s）—— 对照 A 的 400/1200 步");
    csv.push_str(&format!("static16384,1200,{},{pb2:.2},{sb2:.1}\n", cb2.len()));

    // 出图：A | B | C | D | 目标（各 W/2 × H/2）
    let (w2, h2) = (W / 2, H / 2);
    let mut panel = |src: &[f32]| -> Vec<u8> {
        let mut o = vec![0u8; w2 * h2 * 3];
        for y in 0..h2 {
            for x in 0..w2 {
                for ch in 0..3 {
                    let mut acc = 0.0f32;
                    for dy in 0..2 {
                        for dx in 0..2 {
                            acc += src[((y * 2 + dy) * W + x * 2 + dx) * 3 + ch];
                        }
                    }
                    o[(y * w2 + x) * 3 + ch] = (acc / 4.0 * 255.0).clamp(0.0, 255.0) as u8;
                }
            }
        }
        o
    };
    let ia = SP::render_ewa(&ca, &views[3], 0, true);
    let ib = SP::render_ewa(&cb, &views[3], 0, true);
    let ic = SP::render_ewa(&c_final, &views[3], 0, true);
    let it = SP::render_ewa(&gt, &views[3], 0, true);
    let p1 = panel(&ia.rgb);
    let p2 = panel(&ib.rgb);
    let p3 = panel(&ic.rgb);
    let p4 = panel(&it.rgb);
    let r: Vec<&[u8]> = vec![&p1, &p2, &p3, &p4];
    let (_pw, _ph, line) = depth_contract::png::hstack(w2, h2, &r, 4, [18, 18, 18]);
    depth_contract::png::write_rgb(&out_dir.join("q61_render.png"), w2 * 4 + 12, h2, &line)?;

    std::fs::write(out_dir.join("q61.csv"), csv)?;
    println!("  已写 q61.csv / q61_render.png（静态4096 | 静态16384 | 梯度densify | 目标）");
    Ok(())
}

fn q60_suite(out_dir: &std::path::Path) -> std::io::Result<()> {
    use depth_contract::budget as B;
    use depth_contract::gi::Rng;
    use depth_contract::math::Vec3 as V3;
    use depth_contract::splat as SP;
    use depth_contract::train::Train;
    const W: usize = 320;
    const H: usize = 240;
    const N: usize = 4096;

    println!("===== 第六十格：EWA 漏了相机 z 轴那一整行 + 形状自由度值不值 =====");

    let mut gt = SP::wall_cloud_hi(N, 0x6020);
    for s in gt.scale.iter_mut() {
        *s = [0.14, 0.14, 0.06];
    }
    for i in 0..N {
        gt.pos[i][2] = 9.0 + 0.001 * (i as f32) / (N as f32);
    }
    let poses: [(f32, f32, f32); 8] = [
        (-4.0, -0.3, 1.0),
        (-3.2, 0.4, 1.5),
        (-2.1, -0.6, 1.0),
        (-0.6, 0.3, 1.2),
        (1.0, -0.4, 1.0),
        (2.4, 0.5, 1.3),
        (3.4, -0.2, 1.1),
        (4.1, 0.6, 1.4),
    ];
    let mk = |(ex, ey, ez): (f32, f32, f32)| {
        let eye = V3::new(ex, ey, ez);
        let aim = V3::new(ex * 0.55, ey * 0.35, 9.0);
        SP::View::new(W, H, eye, (aim - eye).normalize(), V3::new(0.0, 1.0, 0.0), 60.0)
    };
    let views: Vec<SP::View> = poses.iter().map(|p| mk(*p)).collect();
    let targets: Vec<SP::Render> = views.iter().map(|v| SP::render_ewa(&gt, v, 0, true)).collect();
    let avg = |c: &B::Cloud| -> f32 {
        let mut s = 0.0f32;
        for k in 0..views.len() {
            s += SP::psnr(&SP::render_ewa(c, &views[k], 0, true), &targets[k], 0.02).0;
        }
        s / views.len() as f32
    };

    // ── A. 同一颗斜视 splat：全式 vs 第 58 格只填两行的旧式
    {
        let v = &views[0];
        let f = v.fwd.normalize();
        let mut r = f.cross(v.up).normalize();
        if r.length() < 1e-3 {
            r = f.cross(V3::new(1.0, 0.0, 0.0)).normalize();
        }
        let u = r.cross(f);
        let fpx = 0.5 * v.h as f32 / (v.fov_y_deg.to_radians() * 0.5).tan();
        let i = 1usize;
        let d = V3::new(gt.pos[i][0], gt.pos[i][1], gt.pos[i][2]) - v.eye;
        let (x, y, z) = (d.dot(r), d.dot(u), d.dot(f));
        let jac: [[f32; 3]; 2] = [
            [fpx / z, 0.0, -fpx * x / (z * z)],
            [0.0, -fpx / z, fpx * y / (z * z)],
        ];
        let cap = 0.25 * ((W * W + H * H) as f32);
        let (cf, rf, _cp) = SP::ewa_conic_pub(
            &gt, i, [r.x, r.y, r.z], [u.x, u.y, u.z], [f.x, f.y, f.z], jac, 0.3, cap,
        );
        // 旧式：s2 只填 p=0,1 两行（相机 z 轴那行留 0）
        let s = SP::cov3_pub(&gt, i);
        let bb = [[r.x, r.y, r.z], [u.x, u.y, u.z], [f.x, f.y, f.z]];
        let mut s2 = [[0.0f32; 3]; 3];
        for pp in 0..3 {
            for qq in 0..3 {
                let mut acc = 0.0f32;
                for a in 0..3 {
                    for b in 0..3 {
                        acc += bb[pp][a] * bb[qq][b] * s[a][b];
                    }
                }
                if pp < 2 {
                    s2[pp][qq] = acc;
                }
            }
        }
        let mut t2 = [[0.0f32; 2]; 2];
        for pp in 0..2 {
            for qq in 0..2 {
                let mut acc = 0.0f32;
                for a in 0..3 {
                    for b in 0..3 {
                        acc += jac[pp][a] * jac[qq][b] * s2[a][b];
                    }
                }
                t2[pp][qq] = acc;
            }
        }
        let (p0, q0, r0) = (t2[0][0] + 0.3, t2[0][1], t2[1][1] + 0.3);
        let det0 = p0 * r0 - q0 * q0;
        let co = [r0 / det0, -q0 / det0, p0 / det0];
        println!("  同一颗斜视 splat（z = {z:.2} m，屏幕横向偏 {x:.1} px）：");
        println!("    全式 J·B Σ Bᵀ Jᵀ：conic [{:.4}, {:.4}, {:.4}]，3σ 半径 {rf:.2} px", cf[0], cf[1], cf[2]);
        println!("    只填两行（第 58 格旧式）：conic [{:.4}, {:.4}, {:.4}]，3σ 半径 {:.2} px",
            co[0], co[1], co[2], 3.0 * (0.5 * (p0 + r0) + (0.25 * (p0 - r0) * (p0 - r0) + q0 * q0).max(0.0).sqrt()).sqrt());
        println!("    → 斜视时椭圆被压扁/缩水，这正是第 58 格 EWA 只到 38.39 dB 的一部分");
    }

    // ── B. 隔离实验：位置/颜色=真值，只把形状搅乱
    let mut init = gt.clone();
    for i in 0..N {
        init.alpha[i] = 0.5;
        for k in 0..48 {
            init.sh[i][k] = 0.0;
        }
    }
    let mut rng = Rng(0x6021);
    for i in 0..N {
        init.scale[i] = [
            0.14 * (0.5 + 1.5 * rng.next()),
            0.14 * (0.5 + 1.5 * rng.next()),
            0.06 * (0.5 + 1.5 * rng.next()),
        ];
        let ax = V3::new(rng.next() - 0.5, rng.next() - 0.5, rng.next() - 0.5).normalize();
        let ang = 6.283_185 * rng.next();
        let (s_, c_) = (ang * 0.5).sin_cos();
        init.rot[i] = [ax.x * s_, ax.y * s_, ax.z * s_, c_];
    }
    println!("  隔离（位置/颜色=真值，只搅乱 scale/rot）：初始化 {:.2} dB", avg(&init));

    let steps = 300usize;
    let mut csv = String::from("arm,lr_cov,steps,psnr,lmin_hits\n");
    let mut base_cloud = init.clone();
    {
        let mut tr = Train::new(init.clone());
        for it in 0..steps {
            tr.step(&views[it % views.len()], &targets[it % views.len()]);
            if it + 1 == steps {
                base_cloud = tr.cloud.clone();
            }
        }
        let p = avg(&tr.cloud);
        println!("  基线（scale/rot 固定，pos/α/dc 可训）：{p:.2} dB");
        csv.push_str(&format!("base,0,{steps},{p:.2},0\n"));
    }

    let mut best: Option<(f32, f32, B::Cloud)> = None; // (psnr, lr, cloud)
    // 第 60 格第二版参数化（Σ = L Lᵀ，对角取 log）之后，1e-3 量级才是有意义的档位：
    // 旧版直接训 Σ 分量时 3e-4 就已经在 0.02 的方差上跳 1.5%/步
    for lrc in [3e-3f32, 1e-3, 1e-4, 1e-5] {
        let mut tr = Train::new_free_cov(init.clone());
        tr.lr_cov = lrc;
        for it in 0..steps {
            tr.step(&views[it % views.len()], &targets[it % views.len()]);
        }
        let p = avg(&tr.cloud);
        let hits = tr.lmin_hits.get();
        println!("  +Σ（lr_cov {lrc:.0e}）：{p:.2} dB ／ λmin<0 兜底 {hits} 次 / {steps} 次 draw");
        csv.push_str(&format!("cov,{lrc:.0e},{steps},{p:.2},{hits}\n"));
        if best.as_ref().map(|b| p > b.0).unwrap_or(true) {
            best = Some((p, lrc, tr.cloud.clone()));
        }
    }
    let (pb, lb, cb) = best.expect("至少一臂");

    // ── B2. 最好那一臂再训到 600 步：多出来的自由度到底是要更多预算，还是根本没用
    {
        let mut tr = Train::new_free_cov(init.clone());
        tr.lr_cov = lb;
        let steps2 = 600usize;
        for it in 0..steps2 {
            tr.step(&views[it % views.len()], &targets[it % views.len()]);
        }
        let p = avg(&tr.cloud);
        println!("  +Σ（lr_cov {lb:.0e}，{steps2} 步）：{p:.2} dB（基线 300 步为参照）");
        csv.push_str(&format!("cov,{lb:.0e},{steps2},{p:.2},{}\n", tr.lmin_hits.get()));
    }

    // ── C. 出图：基线 | +Σ | 目标
    let w2 = W / 2;
    let h2 = H / 2;
    let img_b = SP::render_ewa(&base_cloud, &views[3], 0, true);
    let img_c = SP::render_ewa(&cb, &views[3], 0, true);
    let img_t = SP::render_ewa(&gt, &views[3], 0, true);
    let mut panel = |src: &[f32], mul: f32| -> Vec<u8> {
        let mut o = vec![0u8; w2 * h2 * 3];
        for y in 0..h2 {
            for x in 0..w2 {
                for ch in 0..3 {
                    let mut acc = 0.0f32;
                    for dy in 0..2 {
                        for dx in 0..2 {
                            acc += src[((y * 2 + dy) * W + x * 2 + dx) * 3 + ch];
                        }
                    }
                    o[(y * w2 + x) * 3 + ch] = (acc / 4.0 * mul * 255.0).clamp(0.0, 255.0) as u8;
                }
            }
        }
        o
    };
    let mut db = vec![0.0f32; W * H * 3];
    let mut dc = vec![0.0f32; W * H * 3];
    for i in 0..W * H {
        for ch in 0..3 {
            db[i * 3 + ch] = (img_b.rgb[i * 3 + ch] - img_t.rgb[i * 3 + ch]).abs();
            dc[i * 3 + ch] = (img_c.rgb[i * 3 + ch] - img_t.rgb[i * 3 + ch]).abs();
        }
    }
    let p1 = panel(&img_b.rgb, 1.0);
    let p2 = panel(&img_c.rgb, 1.0);
    let p3 = panel(&img_t.rgb, 1.0);
    let p4 = panel(&db, 8.0);
    let p5 = panel(&dc, 8.0);
    let p6 = panel(&img_t.rgb, 1.0);
    let r1: Vec<&[u8]> = vec![&p1, &p2, &p3];
    let (_a, _b, line1) = depth_contract::png::hstack(w2, h2, &r1, 4, [18, 18, 18]);
    let r2: Vec<&[u8]> = vec![&p4, &p5, &p6];
    let (_c, _d, line2) = depth_contract::png::hstack(w2, h2, &r2, 4, [18, 18, 18]);
    let rows: Vec<&[u8]> = vec![line1.as_slice(), line2.as_slice()];
    let (pw, ph, img) = depth_contract::png::vstack(w2 * 3 + 8, &rows, h2, 4, [18, 18, 18]);
    depth_contract::png::write_rgb(&out_dir.join("q60_render.png"), pw, ph, &img)?;

    std::fs::write(out_dir.join("q60.csv"), csv)?;
    println!("  最好一臂（lr_cov {lb:.0e}）{pb:.2} dB；已写 q60.csv / q60_render.png（上排 基线|+Σ|目标，下排 前两者差×8|目标）");
    Ok(())
}

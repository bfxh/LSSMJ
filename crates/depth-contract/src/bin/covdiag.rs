// 诊断：Σ 参数化四件事 + lr_cov 扫描
use depth_contract::budget as B;
use depth_contract::gi::Rng;
use depth_contract::math::Vec3 as V3;
use depth_contract::splat as SP;
use depth_contract::train::Train;

const W: usize = 320;
const H: usize = 240;
const N: usize = 4096;

fn mk((ex, ey, ez): (f32, f32, f32)) -> SP::View {
    let eye = V3::new(ex, ey, ez);
    let aim = V3::new(ex * 0.55, ey * 0.35, 9.0);
    SP::View::new(W, H, eye, (aim - eye).normalize(), V3::new(0.0, 1.0, 0.0), 60.0)
}

fn avg(c: &B::Cloud, vs: &[SP::View], tg: &[SP::Render]) -> f32 {
    let mut s = 0.0;
    for k in 0..vs.len() {
        s += SP::psnr(&SP::render_ewa(c, &vs[k], 0, true), &tg[k], 0.02).0;
    }
    s / vs.len() as f32
}

fn quat(axis: V3, ang: f32) -> [f32; 4] {
    let a = axis.normalize();
    let (s, c) = (ang * 0.5).sin_cos();
    [a.x * s, a.y * s, a.z * s, c]
}

fn main() {
    // ── 3) Σ 梯度 vs 有限差：一颗铺满半屏的 splat，损失才够敏感
    {
        let v = SP::View::new(
            64,
            64,
            V3::new(0.0, 0.0, 0.0),
            V3::new(0.0, 0.0, 1.0),
            V3::new(0.0, 1.0, 0.0),
            60.0,
        );
        let base_cloud = B::Cloud {
            pos: vec![[0.0, 0.0, 3.0]],
            scale: vec![[0.4, 0.22, 0.1]],
            rot: vec![[0.0, 0.0, 0.0, 1.0]],
            alpha: vec![0.9],
            sh: vec![[0.0; 48]],
            sh_deg: 0,
        };
        let mut tc = base_cloud.clone();
        for ch in [0usize, 16, 32] {
            tc.sh[0][ch] = (0.5f32 + 0.1) / 0.28209478;
        }
        let tgt = SP::render_ewa(&tc, &v, 0, true);
        let mut tr = Train::new_free_cov(base_cloud.clone());
        let gg = tr.grad_only(&v, &tgt);
        let base = tr.loss(&v, &tgt);
        // grad_only 的口径是"逐像素求和 /3"，loss() 是"逐像素平均" —— 差一个 npix
        let scale = 1.0 / (v.w * v.h) as f32;
        println!("  toy 1 颗：L1={base:.5}  ∂L/∂sxx 解析 {:.6}（折成 mean 口径 {:.6}）", gg[7], gg[7] * scale);
        for eps in [1e-5f32, 1e-4, 1e-3, 1e-2] {
            let mut t4 = Train::new_free_cov(base_cloud.clone());
            t4.theta[7] += eps;
            t4.sync();
            let lp = t4.loss(&v, &tgt);
            let fd = (lp - base) / eps;
            println!("    eps {eps:.0e} 有限差 {fd:.6}（比值 {:.3}）", gg[7] * scale / fd);
        }
        // 只训 Σ 的爬坡测试：梯度符号对的话 L1 应该降
        println!("  只训 Σ 30 步（lr_cov 2e-3）：");
        let mut t5 = Train::new_free_cov(base_cloud.clone());
        t5.lr_cov = 2e-3;
        t5.lr_pos = 0.0;
        t5.lr_alpha = 0.0;
        t5.lr_dc = 0.0;
        for it in 0..30 {
            t5.step(&v, &tgt);
            if it % 6 == 5 {
                println!("    iter {}：L1 {:.5}", it + 1, t5.loss(&v, &tgt));
            }
        }
    }

    // ── 4) 打散 scale/rot 后训练：基线 vs +Σ（lr_cov 扫描）
    let mut gt = SP::wall_cloud_hi(N, 0x5920);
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
    let views: Vec<SP::View> = poses.iter().map(|p| mk(*p)).collect();
    let targets: Vec<SP::Render> = views.iter().map(|v| SP::render_ewa(&gt, v, 0, true)).collect();

    let mut rng = Rng(0x6031);
    let mut init = gt.clone();
    for i in 0..N {
        init.pos[i] = [-6.0 + 12.0 * rng.next(), -4.0 + 8.0 * rng.next(), 8.4 + 1.2 * rng.next()];
        init.alpha[i] = 0.5;
        for k in 0..48 {
            init.sh[i][k] = 0.0;
        }
        let f0 = 0.5 + 1.5 * rng.next();
        let f1 = 0.5 + 1.5 * rng.next();
        let f2 = 0.5 + 1.5 * rng.next();
        init.scale[i] = [0.14 * f0, 0.14 * f1, 0.06 * f2];
        init.rot[i] = quat(
            V3::new(rng.next() - 0.5, rng.next() - 0.5, rng.next() - 0.5),
            6.283 * rng.next(),
        );
    }
    println!("  打散后 初始化 {:.2} dB", avg(&init, &views, &targets));

    // 隔离实验：位置/颜色从真值出发、只有形状被搅乱
    let mut init2 = gt.clone();
    for i in 0..N {
        init2.alpha[i] = 0.5;
        for k in 0..48 {
            init2.sh[i][k] = 0.0;
        }
    }
    let mut rng2 = Rng(0x6032);
    for i in 0..N {
        let f0 = 0.5 + 1.5 * rng2.next();
        let f1 = 0.5 + 1.5 * rng2.next();
        let f2 = 0.5 + 1.5 * rng2.next();
        init2.scale[i] = [0.14 * f0, 0.14 * f1, 0.06 * f2];
        init2.rot[i] = quat(V3::new(rng2.next() - 0.5, rng2.next() - 0.5, rng2.next() - 0.5), 6.283 * rng2.next());
    }
    println!("  隔离：位置=真值、形状被搅乱 → 初始化 {:.2} dB", avg(&init2, &views, &targets));
    let mut a2 = Train::new(init2.clone());
    for it in 0..300 {
        a2.step(&views[it % 8], &targets[it % 8]);
    }
    println!("  隔离 300 步 基线（形状固定）{:.2} dB", avg(&a2.cloud, &views, &targets));
    {
        let mut tq = Train::new_free_cov(init2.clone());
        for k in 0..8 {
            tq.render(&views[k]);
        }
        println!(
            "  λmin<0 兜底命中：{} / {} 次 draw（{:.1}%）",
            tq.lmin_hits.get(),
            8 * N,
            100.0 * tq.lmin_hits.get() as f32 / (8 * N) as f32
        );
        let mut tq2 = Train::new_free_cov(gt.clone());
        for k in 0..8 {
            tq2.render(&views[k]);
        }
        println!(
            "  真值形状下兜底命中：{} 次（{:.1}%）",
            tq2.lmin_hits.get(),
            100.0 * tq2.lmin_hits.get() as f32 / (8 * N) as f32
        );
    }
    for lrc in [3e-3f32, 1e-3, 1e-4, 1e-5] {
        let mut b2 = Train::new_free_cov(init2.clone());
        b2.lr_cov = lrc;
        for it in 0..300 {
            b2.step(&views[it % 8], &targets[it % 8]);
        }
        println!(
            "  隔离 300 步 +Σ（lr_cov {lrc:.0e}）{:.2} dB ／ 兜底 {} 次",
            avg(&b2.cloud, &views, &targets),
            b2.lmin_hits.get()
        );
    }

}

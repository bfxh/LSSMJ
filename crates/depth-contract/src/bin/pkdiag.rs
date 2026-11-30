// 诊断：训练前 100 步后，pack→unpack 到底损失了什么
use depth_contract::budget as B;
use depth_contract::gi::Rng;
use depth_contract::train::Train;
use depth_contract::math::Vec3 as V3;
use depth_contract::splat as SP;

const W: usize = 320;
const H: usize = 240;

fn mk((ex, ey, ez): (f32, f32, f32)) -> SP::View {
    let eye = V3::new(ex, ey, ez);
    let aim = V3::new(ex * 0.55, ey * 0.35, 9.0);
    let fwd = (aim - eye).normalize();
    SP::View::new(W, H, eye, fwd, V3::new(0.0, 1.0, 0.0), 60.0)
}

fn avg_psnr(c: &B::Cloud, vs: &[SP::View], tg: &[SP::Render]) -> f32 {
    let mut s = 0.0;
    for k in 0..vs.len() {
        let r = SP::render_ewa(c, &vs[k], 0, true);
        s += SP::psnr(&r, &tg[k], 0.02).0;
    }
    s / vs.len() as f32
}

fn stats(tag: &str, a: &B::Cloud, b: &B::Cloud) {
    let mut mp = 0.0f32;
    let mut ma = 0.0f32;
    let mut ms = 0.0f32;
    let mut ap = [0.0f32; 3];
    let mut lo = [9e9f32; 3];
    for i in 0..a.len() {
        for k in 0..3 {
            mp = mp.max((a.pos[i][k] - b.pos[i][k]).abs());
            ap[k] += a.pos[i][k];
            lo[k] = lo[k].min(a.pos[i][k]);
        }
        ma = ma.max((a.alpha[i] - b.alpha[i]).abs());
        for k in 0..3 {
            ms = ms.max((a.scale[i][k] - b.scale[i][k]).abs());
        }
    }
    println!(
        "  {tag}: Δpos max {mp:.4} m  Δalpha max {ma:.4}  Δscale max {ms:.4}  bbox_min {:?}  mean {:?}",
        lo,
        [ap[0] / a.len() as f32, ap[1] / a.len() as f32, ap[2] / a.len() as f32]
    );
}

fn main() {
    let n = 4096usize;
    let mut gt = SP::wall_cloud_hi(n, 0x5920);
    for s in gt.scale.iter_mut() {
        *s = [0.14, 0.14, 0.06];
    }
    for i in 0..n {
        gt.pos[i][2] = 9.0 + 0.001 * (i as f32) / (n as f32);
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

    let mut rng = Rng(0x5921);
    let mut init = gt.clone();
    for i in 0..n {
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

    let lay = B::Layout::new(0);
    println!("layout 0: {} B/splat", lay.packed());

    let ib = B::pack(&init, &lay);
    let iun = B::unpack(&ib, &lay).expect("u");
    stats("init 原 ⇄ 解包", &init, &iun);
    println!(
        "  init 原 {:.2} dB  →  解包后 {:.2} dB",
        avg_psnr(&init, &views, &targets),
        avg_psnr(&iun, &views, &targets)
    );

    let gb = B::pack(&gt, &lay);
    let gun = B::unpack(&gb, &lay).expect("u");
    stats("gt   原 ⇄ 解包", &gt, &gun);
    println!(
        "  gt   原 {:.2} dB  →  解包后 {:.2} dB",
        avg_psnr(&gt, &views, &targets),
        avg_psnr(&gun, &views, &targets)
    );

    let mut tr = Train::new(init.clone());
    for it in 0..100 {
        tr.step(&views[it % views.len()], &targets[it % views.len()]);
    }
    println!(
        "训练 100 步：{:.2} dB",
        avg_psnr(&tr.cloud, &views, &targets)
    );
    stats("trained ⇄ 解包", &tr.cloud, &tr.cloud);
    let tb = B::pack(&tr.cloud, &lay);
    let tun = B::unpack(&tb, &lay).expect("u");
    stats("trained 原 ⇄ 解包", &tr.cloud, &tun);
    println!(
        "  trained 原 {:.2} dB  →  解包后 {:.2} dB",
        avg_psnr(&tr.cloud, &views, &targets),
        avg_psnr(&tun, &views, &targets)
    );
}

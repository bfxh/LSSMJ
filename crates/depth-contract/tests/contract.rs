//! 深度契约的断言。锁住"哪种写法会坏、坏在哪"。

use depth_contract::math::linear_to_ndc;
use depth_contract::render::{crawl, l1, render, Img, Metrics, Mode, Render};
use depth_contract::scene::{occluder_camera, occluder_scene, orbit_camera, testbed_scene};
use depth_contract::tiled::{render_tiled, render_tiled_with, TileOpts};
use depth_contract::attrib::{
    bbox_gids, decomp, diff_metrics, mask_bbox, mask_gids, perturb, Channel,
};
use depth_contract::contact::world_pos;
use depth_contract::ws::{
    corrupt_demo, diff, index_diff, param_invariants, Event, Gid, WeightSet,
};

const W: usize = 320;
const H: usize = 180;
const LAMBDA: f32 = 0.05;

fn max_channel_diff(a: &Img, b: &Img) -> u8 {
    a.rgb
        .iter()
        .zip(b.rgb.iter())
        .map(|(x, y)| (*x as i16 - *y as i16).unsigned_abs() as u8)
        .max()
        .unwrap_or(0)
}

fn shot(angle: f32, mode: Mode) -> (Metrics, Img) {
    let scene = testbed_scene();
    let cam = orbit_camera(angle, W, H);
    let r = render(&scene, &cam, mode, LAMBDA);
    (r.metrics, r.img)
}

/// 契约 1：物理参考自己不能漏、也不能丢。
#[test]
fn clip_is_the_reference() {
    let (m, _) = shot(20.0, Mode::Clip);
    assert!(m.leak_alpha < 1e-6, "Clip 漏了 {} 个 alpha 单位", m.leak_alpha);
    assert!(m.lost_alpha < 1e-6, "Clip 丢了 {} 个 alpha 单位", m.lost_alpha);
}

/// 契约 2：整颗判定会把面后的质量整片刷上来。
#[test]
fn per_splat_leaks_heavily() {
    let (m, _) = shot(20.0, Mode::PerSplat);
    assert!(
        m.leak_alpha > 100.0,
        "PerSplat 只漏了 {:.1}，场景没构造出骑脸簇？",
        m.leak_alpha
    );
}

/// 契约 3：拿中心深度判定，比拿射线深度判定漏得多（几何正确性）。
#[test]
fn center_depth_leaks_more_than_ray_depth() {
    let (naive, _) = shot(20.0, Mode::Naive);
    let (ray, _) = shot(20.0, Mode::RayBinary);
    assert!(
        naive.leak_alpha > ray.leak_alpha,
        "中心深度漏 {:.1} 应大于射线深度漏 {:.1}",
        naive.leak_alpha,
        ray.leak_alpha
    );
    assert!(
        naive.leak_alpha > 100.0,
        "中心深度几乎没漏（{:.1}），场景没验出来",
        naive.leak_alpha
    );
}

/// 契约 4：射线二值判定会过度丢弃——硬边界的代价。
///
/// 两种二值写法错的方向是相反的：
///   中心深度 → 整颗一起决定，容易"太肥"（透光）
///   射线二值 → 逐像素一刀切，容易"太瘦"（边界变薄、出洞）
/// 只有 CDF 截断两个方向都不偏。
#[test]
fn ray_binary_overdrops_at_boundary() {
    let (naive, _) = shot(20.0, Mode::Naive);
    let (ray, _) = shot(20.0, Mode::RayBinary);
    assert!(
        ray.lost_alpha > naive.lost_alpha,
        "射线二值丢了 {:.1}，应多于中心深度的 {:.1}",
        ray.lost_alpha,
        naive.lost_alpha
    );
}

/// 契约 5：线性深度和 NDC 混着比，远处会整体反序。
#[test]
fn mixing_linear_and_ndc_flips_order() {
    let near = 0.05;
    let far = 200.0;
    let mesh_near = linear_to_ndc(1.0, near, far);
    assert!(6.0 > 1.0);
    assert!(6.0 > mesh_near, "近处碰巧一致，所以这个 bug 很难被发现");

    let mesh_far = linear_to_ndc(100.0, near, far);
    assert!(60.0 < 100.0, "线性空间：高斯在 mesh 前面");
    assert!(
        60.0 > mesh_far,
        "线性高斯 vs NDC mesh → 被判成在后面。这就是必须归一化的原因"
    );
}

/// 复算：同一输入两次跑，逐字节一致。
#[test]
fn render_is_bitwise_deterministic() {
    let (m1, a) = shot(0.0, Mode::Clip);
    let (m2, b) = shot(0.0, Mode::Clip);
    assert_eq!(a.rgb, b.rgb);
    assert_eq!(m1.leak_alpha, m2.leak_alpha);
}

/// l1 不是摆设：两张不同的图必须差出非零值。
#[test]
fn l1_detects_difference() {
    let (_, a) = shot(20.0, Mode::Naive);
    let (_, b) = shot(20.0, Mode::Clip);
    assert!(l1(&a, &b) > 0.0, "Naive 和 Clip 一模一样，等于没实现");
}

/// 契约 6：转镜头时不闪 —— 实体表面的覆盖率不能逐帧跳。
///
/// 这是"整颗出手率"测不出来的东西：一颗高斯整体还在，但它在表面上
/// 画出的边界可以把整条边挪几个像素。所以要逐像素比覆盖率。
/// 契约 6：转镜头时不闪 —— 实体表面的覆盖率不能逐帧跳。
///
/// 这是"整颗出手率"测不出来的东西：一颗高斯整体还在，但它在表面上
/// 画出的边界可以把整条边挪几个像素。所以要逐像素比覆盖率。
///
/// 注意必须在 720×400 下断言：低分辨率（320×180）时 CDF 本身也会被
/// 采样成 16 个 >0.35 的台阶（那是平滑函数被粗采样，不是硬边界），
/// 只有分辨率够高，clip 的台阶才会消失，而二值写法不会。
#[test]
fn surface_crawl_is_only_zero_for_clip() {
    const CW: usize = 720;
    const CH: usize = 400;
    let scene = testbed_scene();
    let jumped = |mode: Mode| -> usize {
        let f: Vec<Render> = [30.0f32, 30.2, 30.4]
            .iter()
            .map(|a| render(&scene, &orbit_camera(*a, CW, CH), mode, LAMBDA))
            .collect();
        crawl(&f[0], &f[1], 0.35) + crawl(&f[1], &f[2], 0.35)
    };

    let naive = jumped(Mode::Naive);
    let ray = jumped(Mode::RayBinary);
    let clip = jumped(Mode::Clip);
    println!("crawl @ {CW}x{CH}: naive={naive} ray-binary={ray} clip={clip}");

    assert!(naive > 20, "Naive 只跳了 {naive} 个像素，场景没验出来");
    assert!(ray > 20, "RayBinary 只跳了 {ray} 个像素，场景没验出来");
    assert_eq!(clip, 0, "Clip 跳了 {clip} 个像素，CDF 不该产生硬边界");
}

/// 契约 7：tile 版必须和逐 splat 版逐像素一致。
///
/// 剔除是"这部分质量根本看不见"，不是"我觉得看不见就丢掉"。
/// 一旦保守性破了，这条会先红。
#[test]
fn tiled_matches_reference_pixelwise() {
    let scene = occluder_scene();
    let cam = occluder_camera(W, H);
    let (tr, _) = render_tiled(&scene, &cam, LAMBDA, 16);
    let r = render(&scene, &cam, Mode::Clip, LAMBDA);

    let maxd = max_channel_diff(&tr.img, &r.img);
    assert!(maxd <= 2, "tile 版与参考最大单像素差 {maxd}/255，剔除不保守");
    assert!(l1(&tr.img, &r.img) < 0.02, "平均差 {:0.4}", l1(&tr.img, &r.img));
}

/// 契约 9：接触阴影必须把"接地暗带"压出来，且不能糊到远处。
///
/// 两个方向一起断言，缺一半就会放跑"把整张画面调暗"这种假货：
///   近带（0–0.25 m）必须显著变暗
///   远带（1.6–2.6 m）必须基本不动 —— 这里一旦变暗就是屏幕空间的假阴影
#[test]
fn contact_shadow_grounds_without_smearing() {
    use depth_contract::contact::{ss_contact, world_pos, Light};
    use depth_contract::scene::base_camera;

    const CW: usize = 320;
    const CH: usize = 210;
    let scene = testbed_scene();
    let cam = base_camera(CW, CH);
    let (r, _) = render_tiled(&scene, &cam, LAMBDA, 16);
    let light = Light::sun();
    // 只要 mesh 接收面：splat 层的深度是覆盖率加权平均，不能当接收面
    let recv: Vec<f32> = r.depth.clone();
    let vis = ss_contact(&recv, &cam, &light, 0.80, 24, 0.02, 1.20);

    let mut near = (0.0f64, 0usize);
    let mut far = (0.0f64, 0usize);
    for y in 0..CH {
        for x in 0..CW {
            let i = y * CW + x;
            if !recv[i].is_finite() {
                continue;
            }
            let p = world_pos(&cam, x, y, recv[i]);
            if p.y > 0.05 || p.y < -0.05 {
                continue; // 只看地面
            }
            let dx = (p.x.abs() - 1.0).max(0.0);
            let dz = (p.z.abs() - 1.0).max(0.0);
            let d = (dx * dx + dz * dz).sqrt();
            if d < 0.25 {
                near.0 += vis[i] as f64;
                near.1 += 1;
            } else if d > 1.6 && d < 2.6 {
                far.0 += vis[i] as f64;
                far.1 += 1;
            }
        }
    }
    let near = near.0 / near.1.max(1) as f64;
    let far = far.0 / far.1.max(1) as f64;
    println!("contact: near(0–0.25m)={near:.3} far(1.6–2.6m)={far:.3}");
    assert!(near < 0.80, "接地带没暗下去（vis={near:.3}）");
    assert!(far > 0.97, "远场被拖脏了（vis={far:.3}）");
}

/// 契约 10：屏幕空间遮蔽**不能**作用在 splat 接收面上。
///
/// 这不是"效果差一点"，是"错得离谱"：splat 的逐像素深度是覆盖率加权的
/// 虚拟面，相邻像素就能跳 0.2 m。拿它当接收面，一半以上的像素会被判成被遮挡。
/// 所以这条要反过来断言：只作用在 mesh 上时，splat 区必须干净。
#[test]
fn screen_space_shadow_must_not_touch_splat_layer() {
    use depth_contract::contact::{ss_contact, Light};
    use depth_contract::scene::base_camera;

    const CW: usize = 320;
    const CH: usize = 210;
    let scene = testbed_scene();
    let cam = base_camera(CW, CH);
    let (r, _) = render_tiled(&scene, &cam, LAMBDA, 16);
    let light = Light::sun();

    let recv: Vec<f32> = r
        .depth
        .iter()
        .zip(r.splat_depth.iter())
        .map(|(d, s)| if d.is_finite() { *d } else { *s })
        .collect();
    let vis_mixed = ss_contact(&recv, &cam, &light, 0.80, 24, 0.02, 1.20);
    let vis_mesh_only: Vec<f32> = (0..CW * CH)
        .map(|i| if r.depth[i].is_finite() { vis_mixed[i] } else { 1.0 })
        .collect();

    let mut dark_mixed = 0usize;
    let mut dark_mesh_only = 0usize;
    let mut n_splat = 0usize;
    for i in 0..CW * CH {
        if r.depth[i].is_finite() || !r.splat_depth[i].is_finite() {
            continue;
        }
        n_splat += 1;
        if vis_mixed[i] < 0.5 {
            dark_mixed += 1;
        }
        if vis_mesh_only[i] < 0.5 {
            dark_mesh_only += 1;
        }
    }
    println!(
        "splat 接收面 {n_splat} 像素：混合深度判黑 {}，只给 mesh 判黑 {}",
        dark_mixed, dark_mesh_only
    );
    assert!(n_splat > 1000, "splat 像素太少（{n_splat}），场景没验出来");
    assert!(
        dark_mixed * 10 > n_splat,
        "混合深度只判黑了 {dark_mixed}/{n_splat}，没复现出噪声"
    );
    assert_eq!(dark_mesh_only, 0, "只给 mesh 时不该动 splat 层");
}

/// 契约 11：反弹光必须把背光面从"零"抬起来。
///
/// 只断言"变亮了"是不够的（把整张图调亮也满足）。这里断言的是
/// **背光面相对于直射的倍率**：直射时它是 0.0003，反弹后必须是两个数量级以上的变化。
#[test]
fn bounce_lifts_the_backlit_face() {
    use depth_contract::gi::{render_gi, GiMode, GiScene};

    const GW: usize = 120;
    const GH: usize = 80;
    let mut scene = GiScene::corner();
    scene.build_bounce_radiance(4);
    let cam = depth_contract::scene::base_camera(GW, GH);

    let direct = render_gi(&scene, &cam, GiMode::Direct, 4, 1);
    let rad1 = render_gi(&scene, &cam, GiMode::Rad1, 4, 1);

    let mut d = 0.0f64;
    let mut r = 0.0f64;
    let mut n = 0usize;
    for i in 0..GW * GH {
        if !(direct.prim[i] == 1 && direct.normal[i].x > 0.9) {
            continue;
        }
        d += depth_contract::gi::luma(direct.rgb[i]) as f64;
        r += depth_contract::gi::luma(rad1.rgb[i]) as f64;
        n += 1;
    }
    let d = d / n.max(1) as f64;
    let r = r / n.max(1) as f64;
    println!("背光面 @ {GW}x{GH}: 直射 {d:.5} → 一次弹射 {r:.5}（{:.0}×）", r / d.max(1e-6));

    assert!(n > 500, "背光面只有 {n} 个像素，场景没验出来");
    assert!(d < 0.01, "直射下背光面就不黑（{d:.4}），这不是背光");
    assert!(r > d * 20.0, "反弹只抬了 {:.1}×（{r:.5}），不够", r / d.max(1e-6));
}

/// 契约 12：常量环境光**不能**替代反弹光。
///
/// 这是"要不要做 GI"的判决式：如果挂一个恒定环境光就能和路径追踪对齐，
/// 那所有 GI 都是浪费。实测它对齐不了 —— 误差是面片一次弹射的 2.4 倍。
#[test]
fn constant_ambient_cannot_replace_bounce() {
    use depth_contract::gi::{luma, render_gi, GiMode, GiScene};

    const GW: usize = 120;
    const GH: usize = 80;
    let mut scene = GiScene::corner();
    scene.build_bounce_radiance(4);
    let cam = depth_contract::scene::base_camera(GW, GH);

    let denv = render_gi(&scene, &cam, GiMode::DirectEnv, 4, 1);
    let rad1 = render_gi(&scene, &cam, GiMode::Rad1, 4, 1);
    let pt2 = render_gi(&scene, &cam, GiMode::Pt(2), 8, 1);

    let mut e_denv = 0.0f64;
    let mut e_rad = 0.0f64;
    for i in 0..GW * GH {
        e_denv += (luma(denv.rgb[i]) as f64 - luma(pt2.rgb[i]) as f64).abs();
        e_rad += (luma(rad1.rgb[i]) as f64 - luma(pt2.rgb[i]) as f64).abs();
    }
    let e_denv = e_denv / (GW * GH) as f64;
    let e_rad = e_rad / (GW * GH) as f64;
    println!("全图 MAE vs PT2：常量环境 {e_denv:.4} / 面片一次弹射 {e_rad:.4}");

    assert!(
        e_denv > e_rad * 1.8,
        "常量环境只差 {:.1}×，GI 白做了？",
        e_denv / e_rad.max(1e-9)
    );
}

/// 契约 8：剔除要真的省下工作，但**不能**剃掉轮廓。
///
/// 曾经的 bug：只按"tile 里最远的面"判剔除，没扣掉"tile 里有背景像素"的情况，
/// 结果高斯被沿着物体轮廓描了一圈边（差值图上一条白线）。
#[test]
fn tiled_culls_only_fully_hidden() {
    let scene = occluder_scene();
    let cam = occluder_camera(W, H);
    let (_, st) = render_tiled(&scene, &cam, LAMBDA, 16);
    assert!(st.cull_ratio() > 0.3, "剔除率只有 {:.3}", st.cull_ratio());

    let (_, st_plain) = render_tiled_with(
        &scene,
        &cam,
        LAMBDA,
        TileOpts { tile_px: 16, cull: false, fast: false },
    );
    assert!(
        st.pixel_evals * 2 < st_plain.pixel_evals,
        "剔除只省了 {} / {} 个像素求值",
        st.pixel_evals,
        st_plain.pixel_evals
    );
}

// ------------------------------------------------------------ 权重空间契约
//
// 前面 14 条锁的是"高斯怎么和 mesh 共存"；这一组锁的是"改一颗高斯之后，
// 你怎么知道改的是哪颗、改坏了没有、改动跑到哪去了"。

/// 契约 15：一次 densify 会把下标全部洗掉，gid 对齐才是真实变更率。
#[test]
fn gid_diff_is_small_where_index_diff_is_noise() {
    let scene = testbed_scene();
    let cam = orbit_camera(20.0, W, H);
    let base = WeightSet::from_scene(&scene);
    let mut dense = base.clone();
    let kids = dense.densify_from_camera(&scene, &cam, 1, 8);
    dense.iter = 1;
    assert_eq!(kids.len(), 16, "8 颗应裂成 16 个子");

    let gd = diff(&base, &dense);
    let id = index_diff(&base, &dense);
    assert_eq!(gd.added.len(), 16);
    assert_eq!(gd.removed.len(), 8, "8 个父 gid 应作废");
    let real = (gd.added.len() + gd.removed.len()) as f32 / base.len() as f32;
    assert!(real < 0.05, "gid 真实变更率 {real:.3}，不该这么大");
    assert!(
        id.other_gid as f32 / id.slots as f32 > 0.8,
        "下标对齐只有 {}/{} 换了人，场景没制造出重排",
        id.other_gid,
        id.slots
    );
}

/// 契约 16：split 之后原 gid 作废，但血统必须留在 history 里。
#[test]
fn split_keeps_lineage_after_parent_is_gone() {
    let scene = testbed_scene();
    let mut ws = WeightSet::from_scene(&scene);
    let kids = ws.split_splat(Gid(0), 7).expect("gid 0 应存在");
    assert!(ws.get(Gid(0)).is_none(), "父 gid 不该还能取到");
    for k in kids {
        let p = ws.history.get(&k.0).expect("子 gid 必须有 history");
        assert_eq!(p.parent, Some(Gid(0)));
        assert!(matches!(p.event, Event::Split));
        assert_eq!(p.iter, 7);
    }
}

/// 契约 17：内容哈希与数组顺序无关，但改一个 bit 必变。
#[test]
fn content_hash_is_order_independent_and_bit_sensitive() {
    let scene = testbed_scene();
    let mut a = WeightSet::from_scene(&scene);
    let h = a.content_hash();
    a.gs.reverse();
    assert_eq!(a.content_hash(), h, "数组顺序不该影响内容哈希");

    let mut b = WeightSet::from_scene(&scene);
    let bits = b.gs[0].opacity.to_bits() ^ 1;
    b.gs[0].opacity = f32::from_bits(bits);
    assert_ne!(b.content_hash(), h, "改一个 bit 哈希却没变");
}

/// 契约 18：文本快照 round-trip 逐位一致（含相机、标签、历史）。
#[test]
fn snapshot_roundtrips_bit_exactly() {
    let scene = testbed_scene();
    let cam = orbit_camera(20.0, W, H);
    let mut ws = WeightSet::from_scene(&scene);
    ws.assign_label(&[Gid(0), Gid(1)], "probe.label");
    let path = std::env::temp_dir().join(format!("ws_contract_{}.wset", std::process::id()));
    ws.save(&path, &cam).expect("写快照");
    let (back, cam2) = WeightSet::load(&path).expect("读快照");
    assert_eq!(back.content_hash(), ws.content_hash(), "快照哈希不一致");
    assert_eq!(back.len(), ws.len());
    assert_eq!(back.labels, ws.labels);
    assert_eq!(back.history.len(), ws.history.len());
    assert_eq!((cam2.w, cam2.h), (cam.w, cam.h));
    let _ = std::fs::remove_file(&path);
}

/// 契约 19：归因分解出的图必须等于生产 clip 路径；份额加 rest 加透光 = 1。
#[test]
fn decomposition_reproduces_clip_and_shares_close() {
    let scene = testbed_scene();
    let cam = orbit_camera(20.0, W, H);
    let ws = WeightSet::from_scene(&scene);
    let d = decomp(&ws, &scene, &cam, LAMBDA);
    let r = render(&scene, &cam, Mode::Clip, LAMBDA);
    assert!(
        max_channel_diff(&d.img, &r.img) <= 2,
        "归因出图和生产 clip 路径差 {}",
        max_channel_diff(&d.img, &r.img)
    );
    for i in 0..W * H {
        if d.count[i] == 0 {
            continue;
        }
        let sum: f32 = (0..d.count[i] as usize).map(|j| d.share[i][j]).sum();
        let total = sum + d.rest[i] + d.final_t[i];
        assert!(
            (total - 1.0).abs() < 2e-3,
            "像素 {i} 份额不闭合：Σshare={sum:.4} rest={:.4} T={:.4}",
            d.rest[i],
            d.final_t[i]
        );
    }
}

/// 契约 20：四通道单点扰动只动自己的像素，且两个通道都必须真的改到画面。
#[test]
fn channel_edits_are_local_but_visible() {
    let scene = testbed_scene();
    let cam = orbit_camera(20.0, W, H);
    let ws = WeightSet::from_scene(&scene);
    let d = decomp(&ws, &scene, &cam, LAMBDA);
    let idx = d
        .stats
        .iter()
        .enumerate()
        .max_by_key(|(_, s)| s.cover_px)
        .map(|(i, _)| i)
        .expect("场景非空");
    let gid = ws.gs[idx].gid;
    let bbox = d.stats[idx].bbox;

    for ch in [Channel::Opacity, Channel::ShDc] {
        let after = perturb(&ws, gid, ch, ch.delta()).expect("扰动应成功");
        let da = decomp(&after, &scene, &cam, LAMBDA);
        let m = diff_metrics(&d.img, &da.img, bbox, 2);
        assert!(m.changed > 0, "{} 没改到任何像素", ch.label());
        assert_eq!(m.outside, 0, "{} 的改动跑到自身包围盒外", ch.label());
    }
}

/// 契约 21：区域选择要分"可见"和"只是投影在框里"。
/// 归因选的每一颗都在区域里有份额；框选一定会多选出被遮住的。
#[test]
fn mask_selection_is_depth_aware_and_bbox_is_not() {
    let scene = testbed_scene();
    let cam = orbit_camera(20.0, W, H);
    let ws = WeightSet::from_scene(&scene);
    let d = decomp(&ws, &scene, &cam, LAMBDA);

    let mut mask = vec![false; W * H];
    for y in 0..H {
        for x in 0..W {
            let z = d.depth[y * W + x];
            if !z.is_finite() {
                continue;
            }
            let p = world_pos(&cam, x, y, z);
            if p.x.abs() <= 1.02 && p.z.abs() <= 1.02 && p.y >= -0.02 && p.y <= 2.02 {
                mask[y * W + x] = true;
            }
        }
    }
    let attr = mask_gids(&d, &mask, 0.02);
    assert!(!attr.is_empty(), "立方体表面没选出高斯");
    let bbox = mask_bbox(&mask, W, H).expect("mask 非空");
    let boxed = bbox_gids(&ws, &cam, bbox);
    assert!(
        boxed.len() > attr.len(),
        "框选 {} 颗不大于归因 {} 颗，场景没构造出深度差",
        boxed.len(),
        attr.len()
    );

    let shares = depth_contract::attrib::mask_gid_shares(&d, &mask);
    for g in &attr {
        assert!(
            shares.get(&g.0).copied().unwrap_or(0.0) > 0.0,
            "归因选了 gid {}，它在 mask 里却没有份额",
            g.0
        );
    }
}

/// 契约 22：参数不变量不是装饰——注入 5 处坏值，6 条门必须全红。
#[test]
fn corrupted_splats_are_caught_by_param_gates() {
    let scene = testbed_scene();
    let good = WeightSet::from_scene(&scene);
    assert!(
        param_invariants(&good).iter().all(|r| r.ok),
        "健康场景不该有红门"
    );
    let bad = corrupt_demo(&good);
    let rows = param_invariants(&bad);
    assert_eq!(rows.len(), 6);
    for r in &rows {
        assert!(!r.ok, "注入坏值后 {} 还是绿的（{}）", r.name, r.value);
    }
}





// ============================================================ 第 6 格：环境光（cubemap → SH9）

/// 契约 23：SH9 重建的辐照度必须贴住暴力半球积分。
/// 锁的是"9 个系数够不够漫反射环境项用这件事"——它必须几乎无损，
/// 否则"加 IBL"就只是换一种糊法。
#[test]
fn sh9_irradiance_matches_brute_force() {
    use depth_contract::ibl as I;
    let scene = I::env_scene(I::v3(0.0, 1.2, 0.0), 20.0, 12000, true);
    let cube = I::capture(&scene, I::v3(0.0, 1.2, 0.0), 64).0;
    let sh = I::sh_project(&cube);

    let mut rng = depth_contract::scene::Rng(0x777);
    let mut worst = 0.0f32;
    let mut mean = 0.0f32;
    let n = 24;
    for _ in 0..n {
        let ct = 1.0 - 2.0 * rng.f();
        let st = (1.0 - ct * ct).max(0.0).sqrt();
        let phi = 2.0 * std::f32::consts::PI * rng.f();
        let nrm = I::v3(st * phi.cos(), ct, st * phi.sin());
        let gt = I::irradiance_brute(nrm, 2048, 0x5A5A);
        let e = I::irradiance_sh(&sh, nrm, 2);
        let r = I::rel_err(e, gt);
        mean += r;
        worst = worst.max(r);
    }
    mean /= n as f32;
    assert!(
        mean < 0.05 && worst < 0.15,
        "SH9 辐照度误差 mean {:.2}% / worst {:.2}%，超出 5%/15% 的门",
        mean * 100.0,
        worst * 100.0
    );
}

/// 契约 24：同一组系数，当辐照度用几乎无损，当辐射亮度用必然崩。
/// 这条是"金属只能是平灰块"的物理解释：反射要的是方向性辐射亮度，
/// 而 3.6° 的太阳在 l≤2 的基里根本存不下来。
#[test]
fn sh9_is_irradiance_not_radiance() {
    use depth_contract::ibl as I;
    let scene = I::env_scene(I::v3(0.0, 1.2, 0.0), 20.0, 12000, true);
    let cube = I::capture(&scene, I::v3(0.0, 1.2, 0.0), 64).0;
    let sh = I::sh_project(&cube);
    let sd = I::sun_dir();

    // 辐照度：对得上的
    let e_gt = I::irradiance_brute(sd, 4096, 0x1234);
    let e_sh = I::irradiance_sh(&sh, sd, 2);
    assert!(
        I::rel_err(e_sh, e_gt) < 0.05,
        "太阳方向辐照度就错了 {:.1}%",
        I::rel_err(e_sh, e_gt) * 100.0
    );

    // 辐亮度：差一个数量级
    let l_gt = I::env_radiance(sd);
    let l_sh = I::radiance_sh(&sh, sd, 2);
    assert!(
        I::rel_err(l_sh, l_gt) > 0.80,
        "SH9 竟然还原了太阳的辐亮度（误差 {:.1}%）—— 那这条结论要重写",
        I::rel_err(l_sh, l_gt) * 100.0
    );
}

/// 契约 25：低分辨率**直接捕获**是错的，必须超采样再降。
/// 高斯壳在低分辨率下是"点采样"：一颗高斯的投影不到 1 个像素时，
/// 像素中心大概率落在它尾巴上，辐照度就抖成 25%。这不是 SH 的锅。
#[test]
fn capture_below_gaussian_footprint_needs_supersampling() {
    use depth_contract::ibl as I;
    let scene = I::env_scene(I::v3(0.0, 1.2, 0.0), 20.0, 12000, true);
    let center = I::v3(0.0, 1.2, 0.0);
    let hi = I::capture(&scene, center, 64).0;

    let mut rng = depth_contract::scene::Rng(0x1357);
    let normals: Vec<_> = (0..16)
        .map(|_| {
            let ct = 1.0 - 2.0 * rng.f();
            let st = (1.0 - ct * ct).max(0.0).sqrt();
            let phi = 2.0 * std::f32::consts::PI * rng.f();
            I::v3(st * phi.cos(), ct, st * phi.sin())
        })
        .collect();
    let truths: Vec<_> = normals
        .iter()
        .map(|n| I::irradiance_brute(*n, 1024, 0x2468))
        .collect();

    let err_of = |c: &I::Cube| -> f32 {
        let sh = I::sh_project(c);
        let mut e = 0.0f32;
        for (k, n) in normals.iter().enumerate() {
            e += I::rel_err(I::irradiance_sh(&sh, *n, 2), truths[k]);
        }
        e / normals.len() as f32
    };

    let direct = err_of(&I::capture(&scene, center, 16).0);
    let down = err_of(&hi.downsample(16));
    assert!(
        down < direct * 0.5,
        "超采样降采样 {:.1}% 没有明显好于直接低分辨率 {:.1}% —— 说明误差不是点采样造成的",
        down * 100.0,
        direct * 100.0
    );
    assert!(down < 0.06, "降采样后还是 {:.1}%，门是 6%", down * 100.0);
}

/// 契约 26：捕获必须读线性 HDR，8bit 会被剪平。
/// 太阳那点辐亮度和天空差 50 倍；8bit 一剪，投出来的 SH9 是一团白，
/// "环境光"就变成一个数值上正确、物理上空的常数。
#[test]
fn capture_must_read_linear_not_8bit() {
    use depth_contract::ibl as I;
    let scene = I::env_scene(I::v3(0.0, 1.2, 0.0), 20.0, 12000, true);
    let (cube, _) = I::capture(&scene, I::v3(0.0, 1.2, 0.0), 64);

    // 线性缓冲里有 >1.0 的像素（HDR 内容真的存在）
    let mut over = 0usize;
    for f in &cube.faces {
        for c in f {
            if c.x > 1.0 || c.y > 1.0 || c.z > 1.0 {
                over += 1;
            }
        }
    }
    assert!(over > 0, "线性缓冲里一个 >1 的像素都没有，HDR 没进到捕获里");
    assert!(
        cube.max_radiance() > 5.0,
        "峰值辐亮度只有 {:.2}，太阳在捕获里已经被压平了",
        cube.max_radiance()
    );
}

/// 契约 27：自己那块几何必须以**黑遮挡体**的身份进探针。
/// 藏起来（Hide）它就不挡自己的光；当发光体（Lit）它自己照亮自己。
/// 判据用**不截断的 cube 积分**，这样"身份"和"SH9 截断"两件事不会混在一起。
#[test]
fn probe_self_geometry_must_be_a_black_occluder() {
    use depth_contract::gi::luma;
    use depth_contract::ibl as I;
    use depth_contract::probe::{self as P, Variant};

    let env = I::env_scene(I::v3(0.0, 1.0, 0.0), 20.0, 12000, true);
    let room = P::room();
    let pts: [(&str, [f32; 3], [f32; 3]); 4] = [
        ("檐下地面", [0.0, 0.02, 0.0], [0.0, 1.0, 0.0]),
        ("檐外地面", [3.2, 0.02, 0.0], [0.0, 1.0, 0.0]),
        ("雨棚顶面", [0.0, 2.22, 0.0], [0.0, 1.0, 0.0]),
        ("雨棚底面", [0.0, 1.98, 0.0], [0.0, -1.0, 0.0]),
    ];
    let mut black_err: Vec<f32> = Vec::new();
    let mut hide_err: Vec<f32> = Vec::new();
    for (nm, pp, nn) in pts {
        let p = I::v3(pp[0], pp[1], pp[2]);
        let n = I::v3(nn[0], nn[1], nn[2]);
        let gt = luma(P::irradiance_occl(p, n, &room.occl, 2048, 0xC0FFEE));
        for (var, acc) in [(Variant::Black, &mut black_err), (Variant::Hide, &mut hide_err)] {
            let c = P::capture_at(&env, &room.tris, p, 96, var);
            let e = luma(I::irradiance_cube(&c, n));
            let r = e / gt - 1.0;
            assert!(r.is_finite(), "{} 真值 {:.4} 太接近 0", nm, gt);
            acc.push(r);
            if var == Variant::Black {
                assert!(
                    r.abs() < 0.12,
                    "{} 用黑遮挡体身份误差 {:.1}%（门 12%）",
                    nm,
                    r * 100.0
                );
            }
        }
    }
    // 被遮住的第 0、3 个点：Hide 必须明显更差（它把雨棚当透明）
    for i in [0usize, 3] {
        assert!(
            hide_err[i].abs() > 3.0 * black_err[i].abs().max(1e-3),
            "第 {} 个点：Hide {:.0}% vs Black {:.1}%，Hide 应该差得多",
            i,
            hide_err[i] * 100.0,
            black_err[i] * 100.0
        );
    }
}

/// 契约 27b：SH9 装不下"只剩一条掠射缝"的辐照度。
/// 雨棚底面的能量 92% 来自地平线上一条一两度宽的缝；cube（不截断）对得上真值，
/// SH9 一平滑就把被挡住的那半天光糊进来，偏 50% 上下。
/// 这条是给引擎的：这种法线不能用 L2 探针，要么高阶、要么退回接触阴影/AO。
#[test]
fn sh9_cannot_hold_a_thin_grazing_ring() {
    use depth_contract::gi::luma;
    use depth_contract::ibl as I;
    use depth_contract::probe as P;

    let env = I::env_scene(I::v3(0.0, 1.0, 0.0), 20.0, 12000, true);
    let room = P::room();
    let p = I::v3(0.0, 1.98, 0.0);
    let n = I::v3(0.0, -1.0, 0.0);
    let gt = luma(P::irradiance_occl(p, n, &room.occl, 4096, 0xC0FFEE));
    let c = P::capture_at(&env, &room.tris, p, 128, P::Variant::Black);
    let e_cube = luma(I::irradiance_cube(&c, n));
    let e_sh9 = luma(I::irradiance_sh(&I::sh_project(&c), n, 2));
    assert!(
        (e_cube / gt - 1.0).abs() < 0.08,
        "cube（不截断）就已经偏 {:.0}%：这个问题不是 SH9 的，别归错因",
        (e_cube / gt - 1.0) * 100.0
    );
    assert!(
        (e_sh9 / gt - 1.0) > 0.3,
        "SH9 只偏 {:.0}% —— 这条薄环没有想象中薄，门要重设",
        (e_sh9 / gt - 1.0) * 100.0
    );
}

/// 契约 28：捕获分辨率必须解析出**掠射带**。
/// 雨棚底面几乎全被自己的雨棚和地面挡住，只剩地平线附近一两度的一条缝在透光；
/// 64²（1.4°/纹素）把这条缝糊掉，投出来偏亮一倍；128² 收敛。
#[test]
fn probe_capture_resolution_must_resolve_grazing_band() {
    use depth_contract::gi::luma;
    use depth_contract::ibl as I;
    use depth_contract::probe as P;

    let env = I::env_scene(I::v3(0.0, 1.0, 0.0), 20.0, 12000, true);
    let room = P::room();
    let p = I::v3(0.0, 1.98, 0.0);
    let n = I::v3(0.0, -1.0, 0.0);
    let gt = luma(P::irradiance_occl(p, n, &room.occl, 4096, 0xC0FFEE));

    let err_at = |res: usize| -> f32 {
        let c = P::capture_at(&env, &room.tris, p, res, P::Variant::Black);
        luma(I::irradiance_cube(&c, n)) / gt - 1.0
    };
    let e64 = err_at(64);
    let e128 = err_at(128);
    assert!(
        e64 > 0.5,
        "64² 只偏 {:.0}% —— 这条缝比预期宽，门就要重设",
        e64 * 100.0
    );
    assert!(
        e128.abs() < 0.12,
        "128² 还是偏 {:.1}%（门 12%）",
        e128 * 100.0
    );
}

/// 契约 29：探针栅格必须显著优于单探针。
/// 量的是"纯视差"：两边都用同一套 SH9，截断与捕获噪声抵消，只剩位置带来的误差。
#[test]
fn probe_grid_must_beat_single_probe() {
    use depth_contract::ibl as I;
    use depth_contract::probe as P;
    use depth_contract::scene::Rng;

    let env = I::env_scene(I::v3(0.0, 1.0, 0.0), 20.0, 12000, true);
    let room = P::room();
    let org = I::v3(-3.0, 0.35, -3.0);
    let cell = I::v3(2.0, 0.7, 2.0);
    let dims = [4usize, 3, 4];
    let grid = P::Grid::build_with_occl(
        &env,
        &room.tris,
        org,
        cell,
        dims,
        48,
        P::Variant::Black,
        &room.occl,
    );
    let mid = org
        + I::v3(
            cell.x * (dims[0] - 1) as f32,
            cell.y * (dims[1] - 1) as f32,
            cell.z * (dims[2] - 1) as f32,
        ) * 0.5;
    let single = I::sh_project(&P::capture_at(&env, &room.tris, mid, 48, P::Variant::Black));

    let mut rng = Rng(0xBEEF);
    let mut acc_g = 0.0f32;
    let mut acc_s = 0.0f32;
    let mut n = 0usize;
    while n < 12 {
        let p = org
            + I::v3(
                rng.f() * cell.x * (dims[0] - 1) as f32,
                rng.f() * cell.y * (dims[1] - 1) as f32,
                rng.f() * cell.z * (dims[2] - 1) as f32,
            );
        if room.occl.iter().any(|b| P::inside(*b, p, 0.15)) {
            continue;
        }
        let d = 1.0 - 2.0 * rng.f();
        let st = (1.0 - d * d).max(0.0).sqrt();
        let phi = 2.0 * std::f32::consts::PI * rng.f();
        let nrm = I::v3(st * phi.cos(), d, st * phi.sin());
        let c = P::capture_at(&env, &room.tris, p, 48, P::Variant::Black);
        let exact = I::irradiance_sh(&I::sh_project(&c), nrm, 2);
        acc_g += I::rel_err(grid.at(p, nrm), exact);
        acc_s += I::rel_err(I::irradiance_sh(&single, nrm, 2), exact);
        n += 1;
    }
    let g = acc_g / n as f32;
    let s = acc_s / n as f32;
    assert!(
        s > 0.08,
        "单探针在这套几何上只差 {:.1}% —— 视差不是问题，这个实验就没意义",
        s * 100.0
    );
    assert!(
        g < s * 0.6,
        "栅格 {:.1}% vs 单探针 {:.1}%：插值没有把视差压下去",
        g * 100.0,
        s * 100.0
    );
}

/// 契约 30：近平面必须**裁剪**，不能整块丢。
/// 一块比近平面还近、但向远处延伸的板，在侧向视图里是**斜插过**近平面的。
/// 旧写法（任一顶点越界就丢整个三角形）在这种视图里一个像素都写不出来 ——
/// 于是它挡不住的天光从侧向漏进来。这正是探针贴在雨棚底下（2 cm）时的情形。
#[test]
fn raster_mesh_must_clip_not_drop_at_near_plane() {
    use depth_contract::ibl as I;
    use depth_contract::render::raster_mesh;
    use depth_contract::scene::{Camera, Scene, Tri};

    let zero = I::v3(0.0, 0.0, 0.0);
    // 水平板在相机上方 2 cm（比 near=5 cm 还近），向 ±4 m 延伸
    let q = [
        I::v3(-4.0, 0.02, -4.0),
        I::v3(4.0, 0.02, -4.0),
        I::v3(4.0, 0.02, 4.0),
        I::v3(-4.0, 0.02, 4.0),
    ];
    let up = I::v3(0.0, 1.0, 0.0);
    let scene = Scene {
        tris: vec![
            Tri { p: [q[0], q[1], q[2]], n: [up; 3], c: [zero; 3] },
            Tri { p: [q[0], q[2], q[3]], n: [up; 3], c: [zero; 3] },
        ],
        splats: vec![],
        bg: zero,
    };
    // 侧向机位：沿 +x 看，板的两个顶点在相机后面（z<0），另两个在 +4 m
    let cam = Camera::new(zero, I::v3(1.0, 0.0, 0.0), 90.0, 0.05, 1000.0, 64, 64);
    let (depth, _) = raster_mesh(&scene, &cam);
    let finite = depth.iter().filter(|d| d.is_finite()).count();
    let total = depth.len();
    assert!(
        finite > total / 100,
        "斜插过近平面的板一个像素都没写出来（finite={}/{}）—— 整块丢了",
        finite,
        total
    );
    // 但也不该把整个视场糊黑：板在侧视图里只是地平线附近的一条带
    assert!(
        finite < total * 3 / 4,
        "{} / {} 个像素都被这块板占了，裁剪后的覆盖范围明显过大",
        finite,
        total
    );
}

/// 契约 31：接缝是**低 mip 问题**，不是立方图本身的问题。
/// 96² 的接缝只有 1%，6²（5.6°/纹素）上到 11% 且峰值 3.1 —— 一眼就能看见立方体的棱。
/// 所以粗糙反射要么把 lod 压在 3（12²）以内，要么别用方框 mip。
#[test]
fn cubemap_seam_is_a_low_mip_problem() {
    use depth_contract::ibl as I;

    let scene = I::env_scene(I::v3(0.0, 1.0, 0.0), 20.0, 24000, true);
    let cube = I::capture(&scene, I::v3(0.0, 1.0, 0.0), 96).0;
    let base = I::seam_jump(&cube);
    assert!(
        base.0 < 0.02,
        "96² 的接缝 mean 已经有 {:.3}，立方图本身就不连续",
        base.0
    );
    let mips = cube.mips();
    let last = I::seam_jump(mips.last().unwrap());
    assert!(
        last.0 > 0.05,
        "最粗一级的接缝只有 {:.3} —— 和'接缝随 mip 变粗恶化'的结论矛盾",
        last.0
    );
    assert!(
        last.1 > 0.5,
        "最粗一级的接缝峰值只有 {:.3}，不到一眼可见的量级",
        last.1
    );
}

/// 契约 32：常量穹顶**看不见本地几何** —— 它是个只和法线有关的函数，
/// 不知道自己在墙角还是在空地上。方块背光面（背后 3.4 m 就是 3.2 m 高的墙）
/// 实测被高估 1.95×，而定点探针误差 4%。
///
/// 这不是"精度差一点"，是量纲错：常量穹顶给的是"悬空平板"的答案。
#[test]
fn const_dome_cannot_see_local_geometry() {
    use depth_contract::gi::{env_irradiance, luma, GiScene};
    use depth_contract::ibl as I;
    use depth_contract::probe::{self as P, Aabb};

    let sc = GiScene::corner();
    let sky = sc.sky;
    let boxes: Vec<Aabb> = sc
        .prims
        .iter()
        .map(|q| Aabb {
            bmin: q.bmin,
            bmax: q.bmax,
        })
        .collect();

    // 均匀天空 + 场景自身当遮挡体：这是"环境项应该等于多少"的唯一真值
    let env_scene = depth_contract::scene::Scene {
        tris: vec![],
        splats: vec![],
        bg: sky,
    };
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }

    for (nm, pp, nn) in [
        ("方块背光面", [1.01, 1.0, 0.0], [1.0, 0.0, 0.0]),
        ("方块顶面", [0.0, 2.01, 0.0], [0.0, 1.0, 0.0]),
    ] {
        let p = I::v3(pp[0], pp[1], pp[2]);
        let n = I::v3(nn[0], nn[1], nn[2]);
        let truth = luma(P::irradiance_occl_fn(p, n, &boxes, 4096, 0xA5A5, |_| sky));
        let konst = luma(env_irradiance(sky, n));
        let s = I::sh_project(&P::capture_at(&env_scene, &tris, p, 96, P::Variant::Black));
        let probe = luma(I::irradiance_sh(&s, n, 2));
        if nm == "方块背光面" {
            let ratio = konst / truth;
            assert!(
                ratio > 1.7 && ratio < 2.2,
                "{} 常量/真值 = {:.2}，不在 [1.7,2.2]（本地遮挡没被算进去的量级）",
                nm,
                ratio
            );
        }
        let e = (probe / truth - 1.0).abs();
        assert!(
            e < 0.12,
            "{} 定点探针误差 {:.1}%（门 12%）",
            nm,
            e * 100.0
        );
    }
}

/// 契约 33：**水平面也不是"常量就对"**。
/// 空地上一块朝上的地板，常量给 π·sky（0.186），真值只有 0.117 —— 高估 60%。
/// 之所以图上看不出来，是因为单次弹射解算器同时少了一次弹射，两个错刚好抵消
/// （第 8 格的拆账：地面环上常量多给 0.0085、缺口 0.0089，抵消 96%）。
#[test]
fn const_dome_is_too_bright_on_flat_ground() {
    use depth_contract::gi::{env_irradiance, luma, GiScene};
    use depth_contract::ibl as I;
    use depth_contract::probe::{self as P, Aabb};

    let sc = GiScene::corner();
    let sky = sc.sky;
    let boxes: Vec<Aabb> = sc
        .prims
        .iter()
        .map(|q| Aabb {
            bmin: q.bmin,
            bmax: q.bmax,
        })
        .collect();
    let env_scene = depth_contract::scene::Scene {
        tris: vec![],
        splats: vec![],
        bg: sky,
    };
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }

    let p = I::v3(3.0, 0.01, 0.0);
    let n = I::v3(0.0, 1.0, 0.0);
    let truth = luma(P::irradiance_occl_fn(p, n, &boxes, 4096, 0xA5A5, |_| sky));
    let konst = luma(env_irradiance(sky, n));
    let s = I::sh_project(&P::capture_at(&env_scene, &tris, p, 96, P::Variant::Black));
    let probe = luma(I::irradiance_sh(&s, n, 2));
    let ratio = konst / truth;
    assert!(
        ratio > 1.45 && ratio < 1.75,
        "空地上常量/真值 = {:.2}，不在 [1.45,1.75]",
        ratio
    );
    let e = (probe / truth - 1.0).abs();
    assert!(e < 0.10, "空地上探针误差 {:.1}%（门 10%）", e * 100.0);
}

/// 契约 36：**天空必须进反射源**。第 5/8 格的面片只吃太阳，于是"天空照亮地板、
/// 地板再照亮背光面"这条通路从来没进过账 —— 它比"再来一次弹射"更大。
/// 实测（240×160）：背光面 0.0428 → 0.0510（+19%），一笔就追平了参照。
#[test]
fn sky_must_be_in_the_bounce_source() {
    use depth_contract::gi::{env_irradiance, luma, render_gi, render_gi_env, GiMode, GiScene};
    use depth_contract::math::Vec3;
    use depth_contract::scene::base_camera;

    const W2: usize = 120;
    const H2: usize = 80;
    let cam = base_camera(W2, H2);
    let sky = GiScene::corner().sky;
    let wall = gi_wall_mask(&cam);

    let mut sun_only = GiScene::corner();
    sun_only.build_bounce_radiance(8);
    let env = |_p: Vec3, n: Vec3| env_irradiance(sky, n);
    let mut with_sky = GiScene::corner();
    with_sky.build_bounce_env(8, 1, &env);

    let a = render_gi(&sun_only, &cam, GiMode::Rad1, 16, 1);
    let b = render_gi_env(&with_sky, &cam, GiMode::RadN(1), 16, 1, &env);
    let ma = gi_mean(&a, &wall);
    let mb = gi_mean(&b, &wall);
    let ratio = mb / ma;
    assert!(
        ratio > 1.10,
        "把天空放进反射源只涨了 {:.1}% —— 这条通路应该是最粗的一段",
        (ratio - 1.0) * 100.0
    );
    assert!(
        ratio < 1.35,
        "涨了 {:.0}%，远超'天空占地板入射 ~20%'的量级，反射源可能被重复计了",
        (ratio - 1.0) * 100.0
    );
    println!("[contract] 天空进反射源：{:.4} → {:.4}（{:+.1}%）", ma, mb, (ratio - 1.0) * 100.0);
}

/// 契约 37：**诺伊曼级数必须收敛到不动点**，而且收敛得很快（每阶只剩 ~65%）。
/// 3 阶与 8 阶的差 < 2%；不收敛说明递归写错了（比如把一弹射重复计 k−1 次）。
#[test]
fn second_order_must_converge_to_a_fixed_point() {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3;
    use depth_contract::probe::{self as P, Variant};
    use depth_contract::scene::base_camera;

    const W2: usize = 120;
    const H2: usize = 80;
    let cam = base_camera(W2, H2);
    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<P::Aabb> = base
        .prims
        .iter()
        .map(|q| P::Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let env_scene = depth_contract::scene::Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &env_scene,
        &tris,
        I::v3(-1.2, 0.3, -1.2),
        I::v3(1.2, 1.2, 1.2),
        [5, 3, 4],
        96,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: Vec3, n: Vec3| grid.at(p, n);
    let wall = gi_wall_mask(&cam);

    let mut s3 = GiScene::corner();
    s3.build_bounce_env(8, 3, &env);
    let mut s8 = GiScene::corner();
    s8.build_bounce_env(8, 8, &env);
    let i3 = render_gi_env(&s3, &cam, GiMode::RadN(3), 16, 1, &env);
    let i8 = render_gi_env(&s8, &cam, GiMode::RadN(8), 16, 1, &env);
    let m3 = gi_mean(&i3, &wall);
    let m8 = gi_mean(&i8, &wall);
    let d = (m8 / m3 - 1.0).abs();
    assert!(
        d < 0.02,
        "3 阶 {:.4} 与 8 阶 {:.4} 差 {:.1}% —— 级数没收敛（或递归重复计了低阶项）",
        m3,
        m8,
        d * 100.0
    );
    // 也必须真的涨过：1 阶明显低于收敛值
    let mut s1 = GiScene::corner();
    s1.build_bounce_env(8, 1, &env);
    let i1 = render_gi_env(&s1, &cam, GiMode::RadN(1), 16, 1, &env);
    let m1 = gi_mean(&i1, &wall);
    assert!(
        m8 / m1 > 1.07,
        "收敛值只比 1 阶高 {:.1}%，说明高阶项根本没进来",
        (m8 / m1 - 1.0) * 100.0
    );
    println!("[contract] 1/3/8 阶：{:.4} / {:.4} / {:.4}", m1, m3, m8);
}

/// 契约 38：**面片粒度对一阶几乎不值（第 5 格 9%），对高阶是决定性的**。
/// 高阶弹射是"面片之间"的传输，离散误差会逐阶复利：221 → 884 片
/// 在背光面上值 +10.5%（0.0459 → 0.0507），把 12% 的缺口补掉 9.4 个点。
#[test]
fn patch_density_matters_more_for_higher_orders() {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3;
    use depth_contract::probe::{self as P, Variant};
    use depth_contract::scene::base_camera;

    const W2: usize = 120;
    const H2: usize = 80;
    let cam = base_camera(W2, H2);
    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<P::Aabb> = base
        .prims
        .iter()
        .map(|q| P::Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let env_scene = depth_contract::scene::Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &env_scene,
        &tris,
        I::v3(-1.2, 0.3, -1.2),
        I::v3(1.2, 1.2, 1.2),
        [5, 3, 4],
        96,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: Vec3, n: Vec3| grid.at(p, n);
    let wall = gi_wall_mask(&cam);

    let mut coarse = GiScene::corner();
    coarse.gather_cull = 0.0;
    coarse.build_bounce_env(8, 8, &env);
    let mut fine = GiScene::corner_detail(2);
    fine.gather_cull = 0.0;
    fine.build_bounce_env(8, 8, &env);
    let ic = render_gi_env(&coarse, &cam, GiMode::RadN(8), 16, 1, &env);
    let iff = render_gi_env(&fine, &cam, GiMode::RadN(8), 16, 1, &env);
    let mc = gi_mean(&ic, &wall);
    let mf = gi_mean(&iff, &wall);
    let ratio = mf / mc;
    assert!(
        ratio > 1.05,
        "221 → 884 片只值 {:.1}%（高阶弹射的离散误差应该更值钱）",
        (ratio - 1.0) * 100.0
    );
    println!(
        "[contract] 面片 221/884 片（8 阶、不剔除）：{:.4} / {:.4}（{:+.1}%）",
        mc,
        mf,
        (ratio - 1.0) * 100.0
    );
}

/// 契约 39：**面片的总面积必须等于这些面的面积**。
/// 第 5–9 格的方块 5 面把对角线当成了边，45 片面积只记 10 m²（真值 20 m²），
/// 而且全塌在底边（`c.y` 恒为 0）—— 这类"几何悄悄缩水"的错只能靠面积守恒抓。
#[test]
fn patch_area_must_match_the_face_area() {
    use depth_contract::gi::GiScene;
    let s = GiScene::corner();
    let faces = GiScene::corner_faces(&s.prims);
    let fa: f32 = faces.iter().map(|f| f.len_u * f.len_v).sum();
    let pa: f32 = s.patches.iter().map(|p| p.area).sum();
    assert!(
        (pa / fa - 1.0).abs() < 0.01,
        "面片总面积 {:.2} m² 与面面积 {:.2} m² 不守恒（面被写成了对角线？）",
        pa,
        fa
    );
    let s2 = GiScene::corner_detail(2);
    let pa2: f32 = s2.patches.iter().map(|p| p.area).sum();
    assert!((pa2 / fa - 1.0).abs() < 0.01, "detail=2 面积 {:.2} 不守恒", pa2);
}

/// 契约 40：**任何面片中心都不能落在实体内部**。内部的面片照样进 gather，
/// 却被实体自己挡住 —— 既不发光也不算遮挡，纯噪声；而且它会悄悄吃掉面积预算。
#[test]
fn no_patch_may_sit_inside_a_solid() {
    use depth_contract::gi::GiScene;
    for s in [GiScene::corner(), GiScene::corner_detail(2)] {
        for p in &s.patches {
            for (k, q) in s.prims.iter().enumerate() {
                let pad = 0.01;
                let inside = p.c.x > q.bmin.x + pad
                    && p.c.x < q.bmax.x - pad
                    && p.c.y > q.bmin.y + pad
                    && p.c.y < q.bmax.y - pad
                    && p.c.z > q.bmin.z + pad
                    && p.c.z < q.bmax.z - pad;
                assert!(!inside, "面片中心 {:?} 落在 prim{} 内部", p.c, k);
            }
        }
    }
}

/// 契约 41：**按"源不匀"细分有天花板**，而且同等片数下打不过均匀格。
/// 实测（240×160）：src .12 → 94.5%（314 片）、src .06 → 94.7%（803 片），
/// 而均匀 884 片是 101.1%。它把片堆在阴影线上，误差却在近场的片-点近似里。
#[test]
fn source_variation_refinement_has_a_ceiling() {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, SplitCrit};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3;
    use depth_contract::probe::{self as P, Variant};
    use depth_contract::scene::base_camera;

    const W2: usize = 120;
    const H2: usize = 80;
    let cam = base_camera(W2, H2);
    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<P::Aabb> = base
        .prims
        .iter()
        .map(|q| P::Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let env_scene = depth_contract::scene::Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &env_scene,
        &tris,
        I::v3(-1.2, 0.3, -1.2),
        I::v3(1.2, 1.2, 1.2),
        [5, 3, 4],
        96,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: Vec3, n: Vec3| grid.at(p, n);
    let wall = gi_wall_mask(&cam);

    let mut means = Vec::new();
    for crit in [SplitCrit::Source(0.12), SplitCrit::Source(0.06)] {
        let (mut s, _) = GiScene::corner_adaptive(&env, crit, 3, 0.10);
        s.gather_cull = 0.0;
        s.build_bounce_env(8, 8, &env);
        let img = render_gi_env(&s, &cam, GiMode::RadN(8), 16, 1, &env);
        means.push(gi_mean(&img, &wall));
    }
    let mut u = GiScene::corner_detail(2);
    u.gather_cull = 0.0;
    u.build_bounce_env(8, 8, &env);
    let iu = render_gi_env(&u, &cam, GiMode::RadN(8), 16, 1, &env);
    let mu = gi_mean(&iu, &wall);

    let d = (means[1] / means[0] - 1.0).abs();
    assert!(
        d < 0.03,
        "314 片 {:.4} → 803 片 {:.4} 还变了 {:.1}%，说明这条判据没有天花板",
        means[0],
        means[1],
        d * 100.0
    );
    assert!(
        mu > means[1] * 1.03,
        "均匀 884 片 {:.4} 没能比自适应 803 片 {:.4} 高出 3% —— 结论要重写",
        mu,
        means[1]
    );
    println!("[contract] 源不匀天花板 {:.4}/{:.4}，均匀884 {:.4}", means[0], means[1], mu);
}

/// 契约 42：**能到 99% 的那条判据（近场距离分级）贵到不可接受**。
/// 实测（240×160）：near 2 → 98.6% / 3089 片 / 643 ms；near 3 → 99.4% / 4391 片 / 1326 ms。
/// 均匀 884 片是 101.1% / 51 ms。"切得更聪明"这条路在不换误差模型的前提下走不通。
#[test]
fn near_field_refinement_is_unaffordable() {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, SplitCrit};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3;
    use depth_contract::probe::{self as P, Variant};
    use depth_contract::scene::base_camera;

    const W2: usize = 120;
    const H2: usize = 80;
    let cam = base_camera(W2, H2);
    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<P::Aabb> = base
        .prims
        .iter()
        .map(|q| P::Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let env_scene = depth_contract::scene::Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &env_scene,
        &tris,
        I::v3(-1.2, 0.3, -1.2),
        I::v3(1.2, 1.2, 1.2),
        [5, 3, 4],
        96,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: Vec3, n: Vec3| grid.at(p, n);
    let wall = gi_wall_mask(&cam);

    let mut s0 = GiScene::corner();
    s0.build_bounce_env(8, 8, &env);
    let _ = s0;
    let (mut src, _) = GiScene::corner_adaptive(&env, SplitCrit::Source(0.06), 3, 0.10);
    src.gather_cull = 0.0;
    src.build_bounce_env(8, 8, &env);
    let i_src = render_gi_env(&src, &cam, GiMode::RadN(8), 16, 1, &env);

    let (mut near, _) = GiScene::corner_adaptive(&env, SplitCrit::Near(2.0), 3, 0.10);
    near.gather_cull = 0.0;
    near.build_bounce_env(8, 8, &env);
    let i_near = render_gi_env(&near, &cam, GiMode::RadN(8), 16, 1, &env);

    let m_src = gi_mean(&i_src, &wall);
    let m_near = gi_mean(&i_near, &wall);
    assert!(
        m_near > m_src * 1.02,
        "近场判据 {:.4} 没能比源不匀 {:.4} 高出 2% —— 那它就更没理由存在",
        m_near,
        m_src
    );
    assert!(
        near.patches.len() > 221 * 10,
        "近场判据只用了 {} 片？低于 2210 片就说明它没在近场加密（实测应为 3089）",
        near.patches.len()
    );
    println!(
        "[contract] near2 {:.4} / {} 片 vs src06 {:.4} / {} 片",
        m_near,
        near.patches.len(),
        m_src,
        src.patches.len()
    );
}

/// 背光面（方块 +x 面）掩码 + 区域均值
fn gi_wall_mask(cam: &depth_contract::scene::Camera) -> Vec<bool> {
    let tp = depth_contract::gi::trace_primary(&depth_contract::gi::GiScene::corner(), cam);
    (0..cam.w * cam.h)
        .map(|i| tp.prim[i] == 1 && tp.normal[i].x > 0.9)
        .collect()
}

fn gi_mean(img: &depth_contract::gi::GiImage, mask: &[bool]) -> f64 {
    let n = mask.iter().filter(|b| **b).count().max(1);
    let mut a = 0.0f64;
    for i in 0..img.w * img.h {
        if mask[i] {
            a += depth_contract::gi::luma(img.rgb[i]) as f64;
        }
    }
    a / n as f64
}

///
/// 这种节点四周全黑，SH9≈0，从数值上看毫无异常；三线性一采就变成"AO 全黑"。
/// 判据只能是几何的：6 条轴射线全中 = 被包住（任意三角网都成立）。
/// 实测（400 节点细栅格）：方块背光面环境项误差 34% → 12%，顶面 15% → 3%。

/// 契约 34：**落在实体内部的探针节点必须修**，否则它会安静地毁掉表面。
///
/// 这种节点四周全黑，SH9≈0，从数值上看毫无异常；三线性一采就变成"AO 全黑"。
/// 判据只能是几何的：6 条轴射线全中 = 被包住（任意三角网都成立）。
/// 实测（400 节点细栅格）：方块背光面环境项误差 34% → 12%，顶面 15% → 3%。
#[test]
fn probe_nodes_inside_solids_must_be_repaired() {
    use depth_contract::gi::{luma, GiScene};
    use depth_contract::ibl as I;
    use depth_contract::probe::{self as P, Aabb};

    let sc = GiScene::corner();
    let sky = sc.sky;
    let boxes: Vec<Aabb> = sc
        .prims
        .iter()
        .map(|q| Aabb {
            bmin: q.bmin,
            bmax: q.bmax,
        })
        .collect();
    let env_scene = depth_contract::scene::Scene {
        tris: vec![],
        splats: vec![],
        bg: sky,
    };
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }

    // 8 个节点的迷你栅格，其中 2 个落在方块里
    let org = I::v3(0.2, 0.9, -0.8);
    let g = P::Grid::build(
        &env_scene,
        &tris,
        org,
        I::v3(1.2, 1.2, 1.2),
        [2, 2, 2],
        64,
        P::Variant::Black,
    );
    let p = I::v3(1.01, 1.0, 0.0);
    let n = I::v3(1.0, 0.0, 0.0);
    let truth = luma(P::irradiance_occl_fn(p, n, &boxes, 4096, 0xA5A5, |_| sky));
    let before = (luma(g.at(p, n)) / truth - 1.0).abs();
    assert!(
        before > 0.20,
        "体内节点没被采到（修复前误差只有 {:.1}%），这个测试的场景不成立",
        before * 100.0
    );

    let mut g = g;
    let fixed = g.fix_entombed(&tris);
    assert!(fixed >= 2, "只修了 {} 个节点，方块里有 2 个", fixed);
    let after = (luma(g.at(p, n)) / truth - 1.0).abs();
    assert!(
        after < before * 0.6,
        "修复后误差 {:.1}%，修复前 {:.1}% —— 修复没起作用",
        after * 100.0,
        before * 100.0
    );
}

/// 契约 43：**核侧面积采样有天花板**。片内 4× 与 16× 子采样几乎一模一样，
/// 而且都追不上"把片切小"（884 片）。实数（120×80，8 阶、关剔除）见打印。
///
/// 这条把"采样不够"这个解释排掉：如果残差是核采样不足，4× → 16× 就该继续涨。
#[test]
fn kernel_quadrature_has_a_ceiling() {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3;
    use depth_contract::probe::{self as P, Variant};
    use depth_contract::scene::base_camera;

    const W2: usize = 120;
    const H2: usize = 80;
    let cam = base_camera(W2, H2);
    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<P::Aabb> = base
        .prims
        .iter()
        .map(|q| P::Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let env_scene = depth_contract::scene::Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &env_scene,
        &tris,
        I::v3(-1.2, 0.3, -1.2),
        I::v3(1.2, 1.2, 1.2),
        [5, 3, 4],
        96,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: Vec3, n: Vec3| grid.at(p, n);
    let wall = gi_wall_mask(&cam);

    let mut point = GiScene::corner();
    point.gather_cull = 0.0;
    point.build_bounce_env(8, 8, &env);
    let mut q4 = GiScene::corner();
    q4.gather_cull = 0.0;
    q4.samples_per_patch = 4;
    q4.build_bounce_env(8, 8, &env);
    let mut q16 = GiScene::corner();
    q16.gather_cull = 0.0;
    q16.samples_per_patch = 16;
    q16.build_bounce_env(8, 8, &env);
    let mut fine = GiScene::corner_detail(2);
    fine.gather_cull = 0.0;
    fine.build_bounce_env(8, 8, &env);

    let mp = gi_mean(&render_gi_env(&point, &cam, GiMode::RadN(8), 8, 1, &env), &wall);
    let m4 = gi_mean(&render_gi_env(&q4, &cam, GiMode::RadN(8), 8, 1, &env), &wall);
    let m16 = gi_mean(&render_gi_env(&q16, &cam, GiMode::RadN(8), 8, 1, &env), &wall);
    let mf = gi_mean(&render_gi_env(&fine, &cam, GiMode::RadN(8), 8, 1, &env), &wall);
    println!(
        "[contract] 核采样 点/4×/16× = {:.4} / {:.4} / {:.4}；均匀 884 片 {:.4}",
        mp, m4, m16, mf
    );
    assert!(m4 / mp > 1.015, "4× 子采样只值 {:.1}%，连第一次都应该可见", (m4 / mp - 1.0) * 100.0);
    assert!(
        (m16 / m4 - 1.0).abs() < 0.01,
        "4× → 16× 涨了 {:.1}% —— 采样还没收敛，那这条天花板就不成立",
        (m16 / m4 - 1.0) * 100.0
    );
    assert!(
        mf / m16 > 1.03,
        "核 16× 已经追平 884 片（{:.4} vs {:.4}），该重写这一格",
        m16,
        mf
    );
}

/// 契约 44：**源侧 × 核侧的"分解式"修正有硬天花板**：两边各 16× 也追不上
/// 均匀切小 4 倍。剩下的是两者的**相关项**（亮的半边离接收点更近），
/// 不是任一单侧的采样问题。这一条判的是"还能不能靠加采样绕过切分"：不能。
#[test]
fn factored_sampling_hits_a_ceiling_below_tessellation() {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3;
    use depth_contract::probe::{self as P, Variant};
    use depth_contract::scene::base_camera;

    const W2: usize = 120;
    const H2: usize = 80;
    let cam = base_camera(W2, H2);
    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<P::Aabb> = base
        .prims
        .iter()
        .map(|q| P::Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let env_scene = depth_contract::scene::Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &env_scene,
        &tris,
        I::v3(-1.2, 0.3, -1.2),
        I::v3(1.2, 1.2, 1.2),
        [5, 3, 4],
        96,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: Vec3, n: Vec3| grid.at(p, n);
    let wall = gi_wall_mask(&cam);

    let mut point = GiScene::corner();
    point.gather_cull = 0.0;
    point.build_bounce_env(8, 8, &env);
    let mut src16 = GiScene::corner();
    src16.gather_cull = 0.0;
    src16.patch_area_samples = 16;
    src16.build_bounce_env(8, 8, &env);
    let mut both = GiScene::corner();
    both.gather_cull = 0.0;
    both.samples_per_patch = 16;
    both.patch_area_samples = 16;
    both.build_bounce_env(8, 8, &env);
    let mut fine = GiScene::corner_detail(2);
    fine.gather_cull = 0.0;
    fine.build_bounce_env(8, 8, &env);

    let mp = gi_mean(&render_gi_env(&point, &cam, GiMode::RadN(8), 8, 1, &env), &wall);
    let ms = gi_mean(&render_gi_env(&src16, &cam, GiMode::RadN(8), 8, 1, &env), &wall);
    let mb = gi_mean(&render_gi_env(&both, &cam, GiMode::RadN(8), 8, 1, &env), &wall);
    let mf = gi_mean(&render_gi_env(&fine, &cam, GiMode::RadN(8), 8, 1, &env), &wall);
    println!(
        "[contract] 点/源16×/源16×核16×/884 片 = {:.4} / {:.4} / {:.4} / {:.4}",
        mp, ms, mb, mf
    );
    assert!(
        ms / mp > 1.02,
        "源侧 16× 只值 {:.1}%，源侧的账算错了？",
        (ms / mp - 1.0) * 100.0
    );
    assert!(
        mb / mf < 0.985,
        "源16×核16× 已追平 884 片（{:.4} vs {:.4}）—— 那「必须切小」这个结论要改",
        mb,
        mf
    );
}

/// 契约 45：**残差堆在竖直面的贴地一带**，不是"整面都暗"。
/// 这决定了下一步的方向：不是换更聪明的面片划分（第 11 格），也不是加采样（43/44），
/// 而是**近场的解析形状因子**（矩形对微分面积，Lambert 公式），因为
/// 1/d² 在片的边上发散，点采样只能从下方逼近。
#[test]
fn near_field_carries_the_patch_residual() {
    use depth_contract::gi::{render_gi_env, GiMode, GiScene, trace_primary};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3;
    use depth_contract::probe::{self as P, Variant};
    use depth_contract::scene::base_camera;

    const W2: usize = 120;
    const H2: usize = 80;
    let cam = base_camera(W2, H2);
    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<P::Aabb> = base
        .prims
        .iter()
        .map(|q| P::Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let env_scene = depth_contract::scene::Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &env_scene,
        &tris,
        I::v3(-1.2, 0.3, -1.2),
        I::v3(1.2, 1.2, 1.2),
        [5, 3, 4],
        96,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: Vec3, n: Vec3| grid.at(p, n);

    let mut coarse = GiScene::corner();
    coarse.gather_cull = 0.0;
    coarse.build_bounce_env(8, 8, &env);
    let mut fine = GiScene::corner_detail(2);
    fine.gather_cull = 0.0;
    fine.build_bounce_env(8, 8, &env);
    let ic = render_gi_env(&coarse, &cam, GiMode::RadN(8), 8, 1, &env);
    let iff = render_gi_env(&fine, &cam, GiMode::RadN(8), 8, 1, &env);

    let tp = trace_primary(&base, &cam);
    let pick = |y0: f32, y1: f32| -> Vec<bool> {
        (0..W2 * H2)
            .map(|i| tp.prim[i] == 1 && tp.normal[i].x > 0.9 && tp.pos[i].y >= y0 && tp.pos[i].y < y1)
            .collect()
    };
    let low = pick(0.0, 0.5);
    let high = pick(1.5, 2.0);
    let ml_c = gi_mean(&ic, &low);
    let ml_f = gi_mean(&iff, &low);
    let mh_c = gi_mean(&ic, &high);
    let mh_f = gi_mean(&iff, &high);
    let r_low = ml_c / ml_f;
    let r_high = mh_c / mh_f;
    println!(
        "[contract] 底部带 221/884 = {:.1}%（{:.4}/{:.4}）；顶部带 = {:.1}%（{:.4}/{:.4}）",
        r_low * 100.0, ml_c, ml_f, r_high * 100.0, mh_c, mh_f
    );
    assert!(
        r_high - r_low > 0.03,
        "底部带与顶部带的缺口只差 {:.1} 个点 —— 残差不是近场主导，这个解释不成立",
        (r_high - r_low) * 100.0
    );
}


/// 契约 46：**二阶矩修正在这个场景里太小，解释不了那 9%**。
///
/// 这一条是写给「我自己的假设」的：我以为点采样偏暗是 1/d⁴ 的凸性（Jensen），
/// 实测 K 的中位只有 1.01、p95 才 1.05 —— 那 9% 不可能从这儿来。
/// 留着它，免得下次又拿一个「看起来很有道理」的解析修正去糊一个几何问题。
#[test]
fn moment_correction_is_too_small_to_explain_the_bias() {
    use depth_contract::gi::{luma, render_gi_env, trace_primary, GiMode, GiScene};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3;
    use depth_contract::probe::{self as P, Variant};
    use depth_contract::scene::base_camera;

    const W2: usize = 120;
    const H2: usize = 80;
    let cam = base_camera(W2, H2);
    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<P::Aabb> = base
        .prims
        .iter()
        .map(|q| P::Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let env_scene = depth_contract::scene::Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &env_scene,
        &tris,
        I::v3(-1.2, 0.3, -1.2),
        I::v3(1.2, 1.2, 1.2),
        [5, 3, 4],
        96,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: Vec3, n: Vec3| grid.at(p, n);
    let wall = gi_wall_mask(&cam);
    let tp = trace_primary(&base, &cam);

    let mut point = GiScene::corner();
    point.gather_cull = 0.0;
    point.build_bounce_env(8, 8, &env);
    let mut mom = GiScene::corner();
    mom.gather_cull = 0.0;
    mom.moments = true;
    mom.build_bounce_env(8, 8, &env);
    let mp = gi_mean(&render_gi_env(&point, &cam, GiMode::RadN(8), 8, 1, &env), &wall);
    let mm = gi_mean(&render_gi_env(&mom, &cam, GiMode::RadN(8), 8, 1, &env), &wall);
    println!(
        "[contract] 矩修正：{:.4} -> {:.4}（{:+.2}%）",
        mp,
        mm,
        (mm / mp - 1.0) * 100.0
    );
    assert!(
        (mm / mp - 1.0).abs() < 0.01,
        "矩修正值 {:.1}% —— 它比预想的大，说明远场近似在这里其实有效，结论要重写",
        (mm / mp - 1.0) * 100.0
    );

    // K 的分布本身也要能复算：中位必须在 1 附近（远场近似；近场那部分被夹住）
    let mut kv: Vec<f32> = Vec::new();
    for i in (0..W2 * H2).step_by(28) {
        if !wall[i] {
            continue;
        }
        for k in 0..mom.patches.len() {
            let v = mom.patches[k].c - tp.pos[i];
            let d2 = v.dot(v);
            if d2 < 1e-6 {
                continue;
            }
            let dir = v * (1.0 / d2.sqrt());
            let cq = tp.normal[i].dot(dir);
            let cp = -(mom.patches[k].n.dot(dir));
            if cq <= 0.0 || cp <= 0.0 {
                continue;
            }
            kv.push(mom.moment_k_at(tp.pos[i], tp.normal[i], k));
        }
    }
    kv.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let med = kv[kv.len() / 2];
    assert!(
        med > 0.98 && med < 1.06,
        "K 中位 {:.3} —— 它明显偏大的话，「点采样偏暗是凸性」这个解释才有戏",
        med
    );
    println!("[contract] K 中位 {:.3}（{} 对）", med, kv.len());
}
/// 契约 47：**闭式形状因子必须和 64×64 中点积分对上**（1% 以内）。
///
/// 这一条是这一格的地基。常数抄错 2π 倍、或四角符号搞反，都会在这里当场炸掉。
#[test]
fn exact_form_factor_matches_quadrature() {
    use depth_contract::gi::{form_factor_exact, GiScene};
    use depth_contract::math::Vec3;

    let s = GiScene::corner_detail(2);
    // 取墙上的一片（法线 −x），接收点放在它正前方：q 在 x=3.0，nq=+x
    let p = s
        .patches
        .iter()
        .filter(|p| p.n.x < -0.9)
        .nth(3)
        .expect("墙上应该有片")
        .clone();
    let q = Vec3::new(p.c.x - 1.2, p.c.y, p.c.z);
    let nq = Vec3::new(1.0, 0.0, 0.0);

    let exact = form_factor_exact(q, nq, &p);
    let mut num = 0.0f64;
    let n = 64usize;
    for i in 0..n {
        for j in 0..n {
            let su = 2.0 * (i as f32 + 0.5) / n as f32 - 1.0;
            let sv = 2.0 * (j as f32 + 0.5) / n as f32 - 1.0;
            let pp = p.c + p.eu * su + p.ev * sv;
            let v = pp - q;
            let d2 = v.dot(v);
            let dir = v * (1.0 / d2.sqrt());
            let cq = nq.dot(dir);
            let cp = -(p.n.dot(dir));
            if cq > 0.0 && cp > 0.0 {
                num += (cp * cq / d2) as f64;
            }
        }
    }
    let num = (num * (p.area / (n * n) as f32) as f64) as f32;
    let rel = (exact / num - 1.0).abs();
    assert!(
        rel < 0.01,
        "闭式 {:.5} vs 求积 {:.5}，差 {:.2}% —— 常数或四角符号不对",
        exact,
        num,
        rel * 100.0
    );
    println!("[contract] 闭式 {:.5} vs 求积 {:.5}（{:+.2}%）", exact, num, (exact / num - 1.0) * 100.0);
}

/// 契约 48：**解析形状因子单独并不能救 221 片**（≤ 点核 +2 个点）。
///
/// 第 12 格说精度只由（源,核）对数决定；这一条把这个说法再钉一次：
/// 就算把核积到解析精确，221 片还是 92%，884 片照样 101%。
#[test]
fn exact_form_factor_alone_does_not_lift_the_patch_grid() {
    use depth_contract::gi::{luma, render_gi_env, trace_primary, GiMode, GiScene};
    use depth_contract::ibl as I;
    use depth_contract::probe::{self as P, Variant};
    use depth_contract::scene::base_camera;

    const W2: usize = 96;
    const H2: usize = 64;
    let cam = base_camera(W2, H2);
    let base = GiScene::corner();
    let sky = base.sky;
    let boxes: Vec<P::Aabb> = base
        .prims
        .iter()
        .map(|q| P::Aabb { bmin: q.bmin, bmax: q.bmax })
        .collect();
    let mut tris = Vec::new();
    for b in &boxes {
        tris.extend(P::box_mesh(*b, I::v3(0.0, 0.0, 0.0)));
    }
    let env_scene = depth_contract::scene::Scene { tris: vec![], splats: vec![], bg: sky };
    let mut grid = P::Grid::build(
        &env_scene,
        &tris,
        I::v3(-1.2, 0.3, -1.2),
        I::v3(1.2, 1.2, 1.2),
        [5, 3, 4],
        96,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let env = |p: depth_contract::math::Vec3, n: depth_contract::math::Vec3| grid.at(p, n);

    let pt4 = depth_contract::gi::render_gi(&base, &cam, GiMode::Pt(4), 64, 1);
    let tp = trace_primary(&base, &cam);
    let wall: Vec<bool> = (0..W2 * H2)
        .map(|i| tp.prim[i] == 1 && tp.normal[i].x > 0.9)
        .collect();
    let nw = wall.iter().filter(|b| **b).count().max(1) as f64;
    let mean = |img: &depth_contract::gi::GiImage| -> f64 {
        let mut a = 0.0f64;
        for i in 0..W2 * H2 {
            if wall[i] {
                a += luma(img.rgb[i]) as f64;
            }
        }
        a / nw
    };
    let t4 = mean(&pt4);

    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(6, 6, &env);
    let img_pt = render_gi_env(&s, &cam, GiMode::RadN(6), 4, 1, &env);
    let mut s2 = GiScene::corner_detail(1);
    s2.gather_cull = 0.0;
    s2.shape_factor = true;
    s2.shape_front_only = true;
    s2.build_bounce_env(6, 6, &env);
    let img_ex = render_gi_env(&s2, &cam, GiMode::RadN(6), 4, 1, &env);

    let a = mean(&img_pt) / t4 * 100.0;
    let b = mean(&img_ex) / t4 * 100.0;
    println!("[contract] 点 221 {:.1}% → 解析 221 {:.1}%（{:+.1} 个点）", a, b, b - a);
    assert!(
        b - a < 2.0,
        "解析形状因子把 221 片抬了 {:.1} 个点 —— 如果真抬得动，第 12 格的结论就要改",
        b - a
    );
}

/// 契约 49：**直角相交几何里，近场片大半跨切线**（墙脚 ≥60%）。
///
/// 闭式是带符号积分；跨切线意味着片里 cos_q<0 的那半会被**减掉**。
/// 这条契约把"闭式在这里几乎不能直接用"变成一个可回归的数字。
#[test]
fn near_field_patches_straddle_the_tangent_plane() {
    use depth_contract::gi::{dist_point_patch, patch_front_facing, GiScene};
    use depth_contract::math::Vec3;

    let s = GiScene::corner_detail(1);
    let cases: [(Vec3, Vec3); 2] = [
        (Vec3::new(4.39, 0.10, 0.0), Vec3::new(-1.0, 0.0, 0.0)), // 墙脚
        (Vec3::new(1.01, 0.10, 0.0), Vec3::new(1.0, 0.0, 0.0)),  // 方块脚
    ];
    let mut tot_all = 0usize;
    let mut strad_all = 0usize;
    for (q, nq) in cases {
        let mut tot = 0usize;
        let mut strad = 0usize;
        for p in &s.patches {
            let w = p.area.sqrt();
            if dist_point_patch(q, p) >= 3.0 * w {
                continue;
            }
            tot += 1;
            if !patch_front_facing(q, nq, p) {
                strad += 1;
            }
        }
        tot_all += tot;
        strad_all += strad;
        println!("[contract] 近场片 {} 片中 {} 片跨切线", tot, strad);
        assert!(
            strad as f32 / tot.max(1) as f32 >= 0.6,
            "跨切线比例 {:.0}% —— 低于 60% 说明几何或判据变了",
            strad as f32 / tot.max(1) as f32 * 100.0
        );
    }
    println!(
        "[contract] 合计 {}/{} = {:.0}% 跨切线",
        strad_all,
        tot_all,
        strad_all as f32 / tot_all.max(1) as f32 * 100.0
    );
}

/// 契约 50：**带符号的闭式会把背半片减掉**（拿它算跨切线的片，会明显小于"只算正侧"的求积）。
///
/// 这是这一格最贵的一课：闭式不是"更准的点核"，它是个**带符号**的积分。
/// 不改用它，就会在墙脚那圈最需要精度的地方给出偏暗 20% 以上的值。
#[test]
fn signed_form_factor_subtracts_back_facing_parts() {
    use depth_contract::gi::{form_factor_exact, patch_front_facing, GiScene};
    use depth_contract::math::Vec3;

    let s = GiScene::corner_detail(1);
    // 墙脚那片地面：墙在 x≥4.4，接收点在墙面正前方 1 cm、高 30 cm
    let q = Vec3::new(4.39, 0.30, 0.0);
    let nq = Vec3::new(-1.0, 0.0, 0.0);
    let p = s
        .patches
        .iter()
        .filter(|p| p.n.y > 0.9)
        .min_by(|a, b| {
            let da = (a.c - q).length();
            let db = (b.c - q).length();
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        })
        .expect("地面片")
        .clone();
    assert!(!patch_front_facing(q, nq, &p), "这片应该跨切线");

    let exact = form_factor_exact(q, nq, &p);
    let mut num = 0.0f64;
    let n = 64usize;
    for i in 0..n {
        for j in 0..n {
            let su = 2.0 * (i as f32 + 0.5) / n as f32 - 1.0;
            let sv = 2.0 * (j as f32 + 0.5) / n as f32 - 1.0;
            let pp = p.c + p.eu * su + p.ev * sv;
            let v = pp - q;
            let d2 = v.dot(v);
            let dir = v * (1.0 / d2.sqrt());
            let cq = nq.dot(dir);
            let cp = -(p.n.dot(dir));
            if cq > 0.0 && cp > 0.0 {
                num += (cp * cq / d2) as f64;
            }
        }
    }
    let num = (num * (p.area / (n * n) as f32) as f64) as f32;
    println!("[contract] 跨切线片：闭式 {:.5} / 只算正侧 {:.5}", exact, num);
    assert!(
        exact <= num * 0.8,
        "闭式 {:.5} vs 只算正侧 {:.5} —— 差得不够多，说明这条「带符号」的教训没被锁住",
        exact,
        num
    );
}
// ---------------------------------------------------------------------------
// 第 14 格：屏幕空间反射
// ---------------------------------------------------------------------------

/// 搭一台 corner 场景 + 一帧（供 SSR 与真值共用），返回 (场景, 帧, env 闭包所需的数据)。
struct SsrRig {
    s: depth_contract::gi::GiScene,
    env: Box<dyn Fn(depth_contract::math::Vec3, depth_contract::math::Vec3) -> depth_contract::math::Vec3>,
}

fn ssr_rig() -> SsrRig {
    use depth_contract::gi::GiScene;
    use depth_contract::ibl as I;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::scene::Scene;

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
        96,
        Variant::Black,
    );
    grid.fix_entombed(&tris);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    let env = Box::new(move |p: depth_contract::math::Vec3, n: depth_contract::math::Vec3| {
        grid.at(p, n)
    });
    s.build_bounce_env(1, 4, &*env);
    SsrRig { s, env }
}

fn ssr_shade_of<'a>(
    s: &'a depth_contract::gi::GiScene,
    env: &'a dyn Fn(depth_contract::math::Vec3, depth_contract::math::Vec3) -> depth_contract::math::Vec3,
) -> Box<
    dyn FnMut(
            depth_contract::math::Vec3,
            depth_contract::math::Vec3,
            usize,
            &mut depth_contract::gi::Rng,
        ) -> depth_contract::math::Vec3
        + 'a,
> {
    Box::new(move |q, nq, prim, rng| {
        let alb = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        depth_contract::math::Vec3::new(
            alb.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            alb.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            alb.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    })
}

/// 契约 51：**反射内容在屏幕里的时候，SSR 几何上就是对的**（打错地方 ≤ 3%、误差 ≤ 12%）。
///
/// 这条是 SSR 的"能行"边界：地面镜 + 正对立方体的机位，反射全在屏幕上。
#[test]
fn ssr_is_geometrically_right_when_the_reflection_is_on_screen() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::math::Vec3;
    use depth_contract::scene::base_camera;

    const W2: usize = 120;
    const H2: usize = 90;
    let rig = ssr_rig();
    let cam = base_camera(W2, H2);
    let gi = render_gi_env(&rig.s, &cam, GiMode::RadN(4), 1, 1, &*rig.env);
    let mut shade = ssr_shade_of(&rig.s, &*rig.env);
    let st = depth_contract::ssr::measure(
        &cam,
        &rig.s,
        &gi,
        &mut *shade,
        depth_contract::gi::GiScene::corner().sky,
        &depth_contract::ssr::SsrParams::default(),
        0,
        Vec3::new(0.0, 1.0, 0.0),
        0.04,
    );
    let bad = st.a_geo_bad as f64 / st.a_geo_tot.max(1) as f64 * 100.0;
    let err = st.a_err_sky / st.a_truth_sum.max(1e-9) * 100.0;
    println!(
        "[contract] A {} px：命中 {:.1}% / 打错 {:.1}% / 误差 {:.1}%",
        st.a_n,
        st.a_hit as f64 / st.a_n.max(1) as f64 * 100.0,
        bad,
        err
    );
    assert!(bad < 3.0, "打错地方 {:.1}% —— 反射全在屏内时它应该是几何正确的", bad);
    assert!(err < 12.0, "反射通道误差 {:.1}% —— 超过 12% 就不是采样噪声了", err);
}

/// 契约 52：**正对一面竖直镜子时，SSR 必然大面积失效**（跑出屏幕 ≥ 80%）。
///
/// 平面镜的反射线水平分量永远和视线反号。你正对镜子，反射里就是你背后 ——
/// 这部分在屏幕外，SSR 看不见，这是**结构**问题，不是采样问题。
#[test]
fn ssr_loses_a_mirror_you_face() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::math::Vec3;
    use depth_contract::scene::Camera;

    const W2: usize = 120;
    const H2: usize = 90;
    let rig = ssr_rig();
    let cam = Camera::new(
        Vec3::new(2.05, 1.35, 0.55),
        Vec3::new(4.40, 1.15, 0.30),
        55.0,
        0.05,
        200.0,
        W2,
        H2,
    );
    let gi = render_gi_env(&rig.s, &cam, GiMode::RadN(4), 1, 1, &*rig.env);
    let mut shade = ssr_shade_of(&rig.s, &*rig.env);
    let st = depth_contract::ssr::measure(
        &cam,
        &rig.s,
        &gi,
        &mut *shade,
        depth_contract::gi::GiScene::corner().sky,
        &depth_contract::ssr::SsrParams::default(),
        2,
        Vec3::new(-1.0, 0.0, 0.0),
        0.04,
    );
    let off = st.a_off as f64 / st.a_n.max(1) as f64 * 100.0;
    let err = st.a_err_sky / st.a_truth_sum.max(1e-9) * 100.0;
    println!(
        "[contract] 正对墙镜：A {} px，命中 {:.1}% / 跑出屏幕 {:.1}% / 误差 {:.1}%",
        st.a_n,
        st.a_hit as f64 / st.a_n.max(1) as f64 * 100.0,
        off,
        err
    );
    assert!(off > 80.0, "跑出屏幕只有 {:.1}% —— 这条几何判据变了，结论要重写", off);
    assert!(err > 40.0, "误差只有 {:.1}% —— 正对镜子不该这么准", err);
}

/// 契约 53：**镜面 fallback 不能拿漫反射辐照度顶**（会把反射整体抬到 1.5× 以上）。
///
/// 辐照度是"余弦加权后的总入射能量"，镜面要的是"沿反射方向看到的辐亮度"。
/// 拿前者当后者，地板会整体发白 —— 这是一眼假的那一类。
#[test]
fn specular_fallback_must_not_be_irradiance() {
    use depth_contract::gi::{render_gi_env, luma, GiMode};
    use depth_contract::math::Vec3;
    use depth_contract::scene::base_camera;

    const W2: usize = 120;
    const H2: usize = 90;
    let rig = ssr_rig();
    let cam = base_camera(W2, H2);
    let gi = render_gi_env(&rig.s, &cam, GiMode::RadN(4), 1, 1, &*rig.env);
    let mut rng = depth_contract::gi::Rng(3);
    let mut shade = ssr_shade_of(&rig.s, &*rig.env);
    let sky = depth_contract::gi::GiScene::corner().sky;
    let f0 = 0.04f32;
    let mut tot_truth = 0.0f64;
    let mut tot_irr = 0.0f64;
    let mut n = 0usize;
    for i in 0..W2 * H2 {
        if !(gi.prim[i] == 0 && gi.normal[i].y > 0.9) {
            continue;
        }
        let p = gi.pos[i];
        let nn = gi.normal[i];
        let v = (p - cam.eye).normalize();
        let fr = depth_contract::ssr::fresnel_dielectric(v.dot(nn), f0);
        let rr = (v - nn * (2.0 * v.dot(nn))).normalize();
        let (tp, tr) = match rig.s.trace(p + nn * 1e-4, rr) {
            Some(h) if h.t < 40.0 => (Some(h.p), shade(h.p, h.n, h.prim, &mut rng)),
            _ => (None, sky),
        };
        let _ = tp;
        let truth = luma(Vec3::new(tr.x * fr, tr.y * fr, tr.z * fr)) as f64;
        let ei = (*rig.env)(p, nn);
        let irr = luma(Vec3::new(ei.x * fr, ei.y * fr, ei.z * fr)) as f64;
        tot_truth += truth;
        tot_irr += irr;
        n += 1;
    }
    let pct = tot_irr / tot_truth * 100.0;
    println!("[contract] 辐照度当镜面 fallback：{:.1}% 的真值（{} px）", pct, n);
    assert!(
        pct > 150.0,
        "辐照度 fallback 只有 {:.1}% —— 它不该这么接近真值，否则这条结论不成立",
        pct
    );
}

/// 契约 54：**SSR 必须跳过"反射面自己反射自己"**（关掉这条判据，掠射带的假命中会从 0.1% 涨到 40%）。
///
/// 平面镜的反射线在掠射时贴着平面滑很远，沿途每个像素的深度都和射线差不到一个厚度 ——
/// 于是"命中"了一整片地面，采样到地面自己（通常更亮）。不做这条，墙脚/地平线那一带就是一片错的亮带。
#[test]
fn ssr_must_skip_the_reflector_itself() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::math::Vec3;
    use depth_contract::scene::base_camera;
    use depth_contract::ssr::{measure, SsrParams};

    const W2: usize = 120;
    const H2: usize = 90;
    let rig = ssr_rig();
    let cam = base_camera(W2, H2);
    let gi = render_gi_env(&rig.s, &cam, GiMode::RadN(4), 1, 1, &*rig.env);
    let sky = depth_contract::gi::GiScene::corner().sky;
    let mut bad = [0.0f64; 2];
    for (k, skip) in [false, true].iter().enumerate() {
        let prm = SsrParams { skip_coplanar: *skip, ..SsrParams::default() };
        let mut shade = ssr_shade_of(&rig.s, &*rig.env);
        let st = measure(
            &cam,
            &rig.s,
            &gi,
            &mut *shade,
            sky,
            &prm,
            0,
            Vec3::new(0.0, 1.0, 0.0),
            0.04,
        );
        bad[k] = st.a_geo_bad as f64 / st.a_geo_tot.max(1) as f64 * 100.0;
        println!(
            "[contract] skip_coplanar={}：命中 {:.1}% / 打错 {:.1}%（{} / {}）",
            skip,
            st.a_hit as f64 / st.a_n.max(1) as f64 * 100.0,
            bad[k],
            st.a_geo_bad,
            st.a_geo_tot
        );
    }
    assert!(
        bad[0] > 25.0,
        "关掉共面判据后假命中只有 {:.1}% —— 这条现象没被复现，判据的理由就不成立",
        bad[0]
    );
    assert!(
        bad[1] < 2.0,
        "打开共面判据后假命中还有 {:.1}% —— 判据没盖住",
        bad[1]
    );
}
// ---------------------------------------------------------------------------
// 第 15 格：反射探针（带视差的立方图）
// ---------------------------------------------------------------------------

fn probe_shade_of<'a>(
    s: &'a depth_contract::gi::GiScene,
    env: &'a dyn Fn(depth_contract::math::Vec3, depth_contract::math::Vec3) -> depth_contract::math::Vec3,
) -> Box<
    dyn FnMut(
            depth_contract::math::Vec3,
            depth_contract::math::Vec3,
            usize,
            &mut depth_contract::gi::Rng,
        ) -> depth_contract::math::Vec3
        + 'a,
> {
    Box::new(move |q, nq, prim, rng| {
        let alb = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        depth_contract::math::Vec3::new(
            alb.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            alb.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            alb.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    })
}

fn room_box() -> (depth_contract::math::Vec3, depth_contract::math::Vec3) {
    (
        depth_contract::math::Vec3::new(-6.98, 0.0, -6.98),
        depth_contract::math::Vec3::new(4.40, 3.20, 6.98),
    )
}

/// 契约 55：**带视差的探针能把 SSR 看不见的那面正对镜子救回来**（误差 ≤ 12%），
/// 而且**视差是必须的**：去掉视差直接按反射方向采样，误差会翻到 20% 以上。
///
/// 探针和 SSR 的分工在这里第一次被数字钉死：SSR 缺的是"屏外的内容"，探针正好有；
/// 探针缺的是"这块内容在哪个方向"，视差补上大半。
#[test]
fn refl_probe_rescues_a_mirror_that_ssr_cannot_see() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::{capture_gi, measure_mirror, MirrorPanels};
    use depth_contract::scene::Camera;

    const W2: usize = 120;
    const H2: usize = 90;
    let rig = ssr_rig();
    let cam = Camera::new(
        Vec3::new(2.05, 1.35, 0.55),
        Vec3::new(4.40, 1.15, 0.30),
        55.0,
        0.05,
        200.0,
        W2,
        H2,
    );
    let gi = render_gi_env(&rig.s, &cam, GiMode::RadN(4), 1, 1, &*rig.env);
    let (bmin, bmax) = room_box();
    let c = Vec3::new(4.28, 1.60, 0.30);
    let mut sh = probe_shade_of(&rig.s, &*rig.env);
    let (cube, pst) = capture_gi(&rig.s, c, 48, &mut *sh);
    let mut pan = MirrorPanels::new(W2, H2);
    let mut sh2 = probe_shade_of(&rig.s, &*rig.env);
    let st = measure_mirror(
        &cam,
        &rig.s,
        &gi,
        &cube,
        c,
        bmin,
        bmax,
        &mut *sh2,
        2,
        Vec3::new(-1.0, 0.0, 0.0),
        0.9,
        0.04,
        &mut pan,
    );
    println!(
        "[contract] 墙镜 {} px：探针 {}²（{} ms）视差 {:.1}% / 误差 {:.1}%；无视差 {:.1}% / 误差 {:.1}%",
        st.n, pst.res, pst.ms, st.par_pct, st.par_err, st.raw_pct, st.raw_err
    );
    assert!(
        st.par_err < 12.0,
        "视差探针误差 {:.1}% —— 它应该能把一面正对的镜子补到 12% 以内",
        st.par_err
    );
    assert!(
        (st.par_pct - 100.0).abs() < 10.0,
        "探针均值 {:.1}% —— 它不该系统性偏亮或偏暗",
        st.par_pct
    );
    assert!(
        st.raw_err > 18.0 && st.raw_err > st.par_err + 10.0,
        "无视差误差只有 {:.1}%（视差 {:.1}%）—— 视差这条结论不成立",
        st.raw_err,
        st.par_err
    );
}

/// 契约 56：**24² 的探针就已经够用**（误差 ≤ 8%），从 24² 加到 96² 只值 3 个点以内。
///
/// 探针的分辨率不是"越高越好"：反射内容在立方图上表现为低频（一块墙、一片天），
/// 采样的瓶颈在视差而不是分辨率。这条决定的是**捕获预算**。
#[test]
fn refl_probe_resolution_saturates_early() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::{capture_gi, measure_mirror, MirrorPanels};
    use depth_contract::scene::Camera;

    const W2: usize = 120;
    const H2: usize = 90;
    let rig = ssr_rig();
    let cam = Camera::new(
        Vec3::new(2.05, 1.35, 0.55),
        Vec3::new(4.40, 1.15, 0.30),
        55.0,
        0.05,
        200.0,
        W2,
        H2,
    );
    let gi = render_gi_env(&rig.s, &cam, GiMode::RadN(4), 1, 1, &*rig.env);
    let (bmin, bmax) = room_box();
    let c = Vec3::new(4.28, 1.60, 0.30);
    let mut errs = Vec::new();
    for res in [24usize, 96] {
        let mut sh = probe_shade_of(&rig.s, &*rig.env);
        let (cube, _p) = capture_gi(&rig.s, c, res, &mut *sh);
        let mut pan = MirrorPanels::new(W2, H2);
        let mut sh2 = probe_shade_of(&rig.s, &*rig.env);
        let st = measure_mirror(
            &cam,
            &rig.s,
            &gi,
            &cube,
            c,
            bmin,
            bmax,
            &mut *sh2,
            2,
            Vec3::new(-1.0, 0.0, 0.0),
            0.9,
            0.04,
            &mut pan,
        );
        println!("[contract] 探针 {}²：误差 {:.1}%", res, st.par_err);
        errs.push(st.par_err);
    }
    assert!(
        errs[0] < 8.0,
        "24² 的探针误差 {:.1}% —— 粗探针应该已经够用",
        errs[0]
    );
    assert!(
        errs[0] - errs[1] < 3.0,
        "24² → 96² 还降了 {:.1} 个点 —— 分辨率没有饱和，这格的预算结论要改",
        errs[0] - errs[1]
    );
}

/// 契约 57：**探针在掠射镜面上崩掉**（地面镜误差 > 50%），而 SSR 在那里只要 7%。
///
/// 这不是探针"参数没调好"，是盒投影视差的固有失效：掠射反射线走得很远，
/// 真实命中点离"盒上那个投影点"差一大截，方向就指错了。
/// 于是 **SSR 与探针的失效区正好互补** —— 这条和契约 52 一起构成分工判据。
#[test]
fn refl_probe_dies_on_grazing_mirrors() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::{capture_gi, measure_mirror, MirrorPanels};
    use depth_contract::scene::base_camera;

    const W2: usize = 120;
    const H2: usize = 90;
    let rig = ssr_rig();
    let cam = base_camera(W2, H2);
    let gi = render_gi_env(&rig.s, &cam, GiMode::RadN(4), 1, 1, &*rig.env);
    let (bmin, bmax) = room_box();
    let c = Vec3::new(0.0, 1.20, 0.0);
    let mut sh = probe_shade_of(&rig.s, &*rig.env);
    let (cube, _p) = capture_gi(&rig.s, c, 48, &mut *sh);
    let mut pan = MirrorPanels::new(W2, H2);
    let mut sh2 = probe_shade_of(&rig.s, &*rig.env);
    let st = measure_mirror(
        &cam,
        &rig.s,
        &gi,
        &cube,
        c,
        bmin,
        bmax,
        &mut *sh2,
        0,
        Vec3::new(0.0, 1.0, 0.0),
        0.9,
        0.04,
        &mut pan,
    );
    println!(
        "[contract] 地面镜 {} px：探针 视差 {:.1}% / 误差 {:.1}%；无视差 {:.1}% / 误差 {:.1}%",
        st.n, st.par_pct, st.par_err, st.raw_pct, st.raw_err
    );
    assert!(
        st.par_err > 50.0,
        "探针在地面镜上只有 {:.1}% 误差 —— 它不该这么好，分工结论要重写",
        st.par_err
    );
    assert!(
        st.par_pct > 120.0,
        "探针在地面镜上均值 {:.1}% —— 掠射时它不但错还偏亮，这才是那块灰的原因",
        st.par_pct
    );
}

/// 契约 58：**同一帧里，两个机制的失效区不重叠**。
///
/// 墙镜：探针 < 12%、SSR > 40%；地面镜：SSR < 12%、探针 > 50%。
/// 合起来就是那句工程判据：**按法线分类决定"哪面镜子归谁"**，不是按效果调参。
#[test]
fn ssr_and_probe_fail_in_disjoint_places() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::{capture_gi, measure_mirror, MirrorPanels};
    use depth_contract::scene::{base_camera, Camera};
    use depth_contract::ssr;

    const W2: usize = 120;
    const H2: usize = 90;
    let rig = ssr_rig();
    let (bmin, bmax) = room_box();

    // 墙镜（正对）
    let wall_cam = Camera::new(
        Vec3::new(2.05, 1.35, 0.55),
        Vec3::new(4.40, 1.15, 0.30),
        55.0,
        0.05,
        200.0,
        W2,
        H2,
    );
    let gi_w = render_gi_env(&rig.s, &wall_cam, GiMode::RadN(4), 1, 1, &*rig.env);
    let mut sh = probe_shade_of(&rig.s, &*rig.env);
    let (cube_w, _p) = capture_gi(&rig.s, Vec3::new(4.28, 1.60, 0.30), 48, &mut *sh);
    let mut pan = MirrorPanels::new(W2, H2);
    let mut sh2 = probe_shade_of(&rig.s, &*rig.env);
    let st_w = measure_mirror(
        &wall_cam,
        &rig.s,
        &gi_w,
        &cube_w,
        Vec3::new(4.28, 1.60, 0.30),
        bmin,
        bmax,
        &mut *sh2,
        2,
        Vec3::new(-1.0, 0.0, 0.0),
        0.9,
        0.04,
        &mut pan,
    );
    let mut sh3 = ssr_shade_of(&rig.s, &*rig.env);
    let ssr_w = ssr::measure(
        &wall_cam,
        &rig.s,
        &gi_w,
        &mut *sh3,
        depth_contract::gi::GiScene::corner().sky,
        &ssr::SsrParams::default(),
        2,
        Vec3::new(-1.0, 0.0, 0.0),
        0.04,
    );
    let ssr_w_err = ssr_w.a_err_sky / ssr_w.a_truth_sum.max(1e-9) * 100.0;

    // 地面镜（掠射）
    let floor_cam = base_camera(W2, H2);
    let gi_f = render_gi_env(&rig.s, &floor_cam, GiMode::RadN(4), 1, 1, &*rig.env);
    let mut sh4 = probe_shade_of(&rig.s, &*rig.env);
    let (cube_f, _p) = capture_gi(&rig.s, Vec3::new(0.0, 1.20, 0.0), 48, &mut *sh4);
    let mut pan2 = MirrorPanels::new(W2, H2);
    let mut sh5 = probe_shade_of(&rig.s, &*rig.env);
    let st_f = measure_mirror(
        &floor_cam,
        &rig.s,
        &gi_f,
        &cube_f,
        Vec3::new(0.0, 1.20, 0.0),
        bmin,
        bmax,
        &mut *sh5,
        0,
        Vec3::new(0.0, 1.0, 0.0),
        0.9,
        0.04,
        &mut pan2,
    );
    let mut sh6 = ssr_shade_of(&rig.s, &*rig.env);
    let ssr_f = ssr::measure(
        &floor_cam,
        &rig.s,
        &gi_f,
        &mut *sh6,
        depth_contract::gi::GiScene::corner().sky,
        &ssr::SsrParams::default(),
        0,
        Vec3::new(0.0, 1.0, 0.0),
        0.04,
    );
    let ssr_f_err = ssr_f.a_err_sky / ssr_f.a_truth_sum.max(1e-9) * 100.0;

    println!(
        "[contract] 墙镜：探针 {:.1}% / SSR {:.1}%　　地面镜：探针 {:.1}% / SSR {:.1}%",
        st_w.par_err, ssr_w_err, st_f.par_err, ssr_f_err
    );
    assert!(
        st_w.par_err < 12.0 && ssr_w_err > 40.0,
        "墙镜上两边没有拉开：探针 {:.1}% / SSR {:.1}%",
        st_w.par_err,
        ssr_w_err
    );
    assert!(
        ssr_f_err < 12.0 && st_f.par_err > 50.0,
        "地面镜上两边没有拉开：SSR {:.1}% / 探针 {:.1}%",
        ssr_f_err,
        st_f.par_err
    );
}
// ---------------------------------------------------------------------------
// 第 16 格：平面反射（mirror camera）
// ---------------------------------------------------------------------------

/// 契约 59：**平面反射在"正对的镜子"上是精确的**（误差 ≤ 6%），
/// 而且**采样索引必须是水平镜像**：恒等索引会掉到 7% 以上，垂直翻更是 80%。
///
/// 镜像相机反射了 `up`，屏幕右向随之翻转 —— 这条是"第一次写 mirror camera 必踩"的坑，
/// 用四种映射的误差把它钉在这里，而不是靠记忆。
#[test]
fn planar_reflection_is_exact_on_a_mirror_you_face() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::{measure_planar, MirrorPanels};
    use depth_contract::scene::Camera;

    const W2: usize = 120;
    const H2: usize = 90;
    let rig = ssr_rig();
    let cam = Camera::new(
        Vec3::new(2.05, 1.35, 0.55),
        Vec3::new(4.40, 1.15, 0.30),
        55.0,
        0.05,
        200.0,
        W2,
        H2,
    );
    let gi = render_gi_env(&rig.s, &cam, GiMode::RadN(4), 1, 1, &*rig.env);
    let mut pan = MirrorPanels::new(W2, H2);
    let mut sh = ssr_shade_of(&rig.s, &*rig.env);
    let st = measure_planar(
        &cam,
        &rig.s,
        &gi,
        Vec3::new(4.40, 0.0, 0.0),
        Vec3::new(-1.0, 0.0, 0.0),
        &mut *sh,
        2,
        Vec3::new(-1.0, 0.0, 0.0),
        0.9,
        0.04,
        &mut pan,
    );
    println!(
        "[contract] 墙镜平面反射：{:.1}% / 误差 {:.1}% / {:.0} ms；索引 恒等 {:.1}% · 水平翻 {:.1}% · 垂直翻 {:.1}% · 双翻 {:.1}%",
        st.pct, st.err, st.ms, st.idx_err[0], st.idx_err[1], st.idx_err[2], st.idx_err[3]
    );
    assert!(st.err < 6.0, "平面反射在墙镜上误差 {:.1}% —— 它应该是几何精确的", st.err);
    assert!(
        st.idx_err[1] + 2.0 < st.idx_err[0] && st.idx_err[2] > 40.0,
        "索引映射判定变了：恒等 {:.1}% / 水平翻 {:.1}% / 垂直翻 {:.1}%",
        st.idx_err[0],
        st.idx_err[1],
        st.idx_err[2]
    );
}

/// 契约 60：**平面反射在"掠射的镜子"上也一样准**（误差 ≤ 6%）。
///
/// 这是它和另外两个方法的根本区别：SSR 在正对镜面上失效（52%），探针在掠射镜面上失效（81%），
/// **只有平面反射在两个镜面上都是同一套代码、同一个精度** —— 因为它没有"方向猜测"这一环。
#[test]
fn planar_reflection_is_exact_on_grazing_mirrors_too() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::{measure_planar, MirrorPanels};
    use depth_contract::scene::base_camera;

    const W2: usize = 120;
    const H2: usize = 90;
    let rig = ssr_rig();
    let cam = base_camera(W2, H2);
    let gi = render_gi_env(&rig.s, &cam, GiMode::RadN(4), 1, 1, &*rig.env);
    let mut pan = MirrorPanels::new(W2, H2);
    let mut sh = ssr_shade_of(&rig.s, &*rig.env);
    let st = measure_planar(
        &cam,
        &rig.s,
        &gi,
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(0.0, 1.0, 0.0),
        &mut *sh,
        0,
        Vec3::new(0.0, 1.0, 0.0),
        0.9,
        0.04,
        &mut pan,
    );
    println!(
        "[contract] 地面镜平面反射：{:.1}% / 误差 {:.1}% / {:.0} ms",
        st.pct, st.err, st.ms
    );
    assert!(
        st.err < 6.0,
        "平面反射在地面镜上误差 {:.1}% —— 它不该在掠射时变差（那正是它相对探针的优势）",
        st.err
    );
}

/// 契约 61：**镜面平面取错 5 cm，平面反射就崩了**（误差 > 50%）。
///
/// 这不是"参数没调好"：平面反射把整台相机镜像过去，平面位置错 5 cm ⇒ 虚拟相机平移 10 cm，
/// 视线几乎全错，而且虚拟相机可能落进镜体内部、被斜裁剪裁掉大半（pct 掉到 15%）。
/// **所以它对"这面镜子到底是不是这么个平面"零容忍** —— 车窗/后视镜能用，车身曲面不能。
#[test]
fn plane_offset_breaks_planar_reflection() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::{measure_planar, MirrorPanels};
    use depth_contract::scene::Camera;

    const W2: usize = 120;
    const H2: usize = 90;
    let rig = ssr_rig();
    let cam = Camera::new(
        Vec3::new(2.05, 1.35, 0.55),
        Vec3::new(4.40, 1.15, 0.30),
        55.0,
        0.05,
        200.0,
        W2,
        H2,
    );
    let gi = render_gi_env(&rig.s, &cam, GiMode::RadN(4), 1, 1, &*rig.env);
    let mut pan = MirrorPanels::new(W2, H2);
    let mut sh = ssr_shade_of(&rig.s, &*rig.env);
    let st = measure_planar(
        &cam,
        &rig.s,
        &gi,
        Vec3::new(4.45, 0.0, 0.0),
        Vec3::new(-1.0, 0.0, 0.0),
        &mut *sh,
        2,
        Vec3::new(-1.0, 0.0, 0.0),
        0.9,
        0.04,
        &mut pan,
    );
    println!(
        "[contract] 平面偏 5 cm：{:.1}% / 误差 {:.1}%",
        st.pct, st.err
    );
    assert!(
        st.err > 50.0,
        "平面偏 5 cm 误差只有 {:.1}% —— 那平面反射就没那么挑平面了，这条结论要改",
        st.err
    );
    assert!(
        st.pct < 40.0,
        "偏 5 cm 时亮度还有 {:.1}% —— 虚拟相机应该已经落进镜体、被裁掉大半",
        st.pct
    );
}
// ---------------------------------------------------------------------------
// 第 17 格：反射混合器（SSR 优先，miss 判天/查探针）
// ---------------------------------------------------------------------------

fn hybrid_rig_for(cam_kind: u8) -> (
    depth_contract::scene::Camera,
    depth_contract::gi::GiScene,
    Box<dyn Fn(depth_contract::math::Vec3, depth_contract::math::Vec3) -> depth_contract::math::Vec3>,
) {
    use depth_contract::math::Vec3;
    use depth_contract::scene::base_camera;

    let r = ssr_rig();
    let cam = if cam_kind == 1 {
        base_camera(120, 90)
    } else {
        depth_contract::scene::Camera::new(
            Vec3::new(2.05, 1.35, 0.55),
            Vec3::new(4.40, 1.15, 0.30),
            55.0,
            0.05,
            200.0,
            120,
            90,
        )
    };
    (cam, r.s, r.env)
}

/// 契约 62：**盲查探针的 fallback 会把掠射镜面整体抬亮**（地面镜 > 130%）。
///
/// 和第 14 格的 172%（辐照度当镜面）是同一条病：地面像素里一半的反射线**本来就是天空**，
/// SSR 走满步数在那类像素上是正确答案；把它换成"探针看到的某个亮面"就直接偏亮。
#[test]
fn blind_fallback_overbrightens_grazing_mirrors() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::hybrid::measure_hybrid;
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::{capture_gi, MirrorPanels};
    use depth_contract::ssr::SsrParams;

    let (cam, s, env) = hybrid_rig_for(1);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &*env);
    let mut sh = probe_shade_of(&s, &*env);
    let (cube, _p) = capture_gi(&s, Vec3::new(0.0, 1.20, 0.0), 48, &mut *sh);
    let (bmin, bmax) = room_box();
    let mut pan = MirrorPanels::new(120, 90);
    let mut sh2 = probe_shade_of(&s, &*env);
    let st = measure_hybrid(
        &cam,
        &s,
        &gi,
        &cube,
        Vec3::new(0.0, 1.20, 0.0),
        bmin,
        bmax,
        &mut *sh2,
        0,
        Vec3::new(0.0, 1.0, 0.0),
        0.9,
        0.04,
        &SsrParams::default(),
        false,
        &mut pan,
    );
    println!(
        "[contract] 地面镜·盲 fallback：{:.1}% / 误差 {:.1}%（SSR {} off {} exh {}）",
        st.pct, st.err, st.ssr_hit, st.ssr_off, st.ssr_exh
    );
    assert!(
        st.pct > 130.0,
        "盲 fallback 只有 {:.1}% —— 它应该明显偏亮，否则这条结论不成立",
        st.pct
    );
    assert!(
        st.ssr_exh > st.n / 5,
        "走满步数的像素只有 {}（{} 中）—— 地面镜里本该是天空的那一半没被复现",
        st.ssr_exh,
        st.n
    );
}

/// 契约 63：**按"反射方向朝上"判天，掠射镜面就回到 99.9% / 误差 3.3%** —— 比 SSR 单独的 6.9% 还准。
///
/// 判据只要一行：`rr.y > 0` 时给天空。它把"本来就是天空"的那一半接住了，
/// 剩下的（方向水平/向下）才交给探针。**fallback 的策略比"用哪个机制"更决定结果。**
#[test]
fn sky_if_up_fallback_fixes_grazing_mirrors() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::hybrid::measure_hybrid;
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::{capture_gi, MirrorPanels};
    use depth_contract::ssr::SsrParams;

    let (cam, s, env) = hybrid_rig_for(1);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &*env);
    let mut sh = probe_shade_of(&s, &*env);
    let (cube, _p) = capture_gi(&s, Vec3::new(0.0, 1.20, 0.0), 48, &mut *sh);
    let (bmin, bmax) = room_box();
    let mut pan = MirrorPanels::new(120, 90);
    let mut sh2 = probe_shade_of(&s, &*env);
    let st = measure_hybrid(
        &cam,
        &s,
        &gi,
        &cube,
        Vec3::new(0.0, 1.20, 0.0),
        bmin,
        bmax,
        &mut *sh2,
        0,
        Vec3::new(0.0, 1.0, 0.0),
        0.9,
        0.04,
        &SsrParams::default(),
        true,
        &mut pan,
    );
    println!(
        "[contract] 地面镜·判天：{:.1}% / 误差 {:.1}%（判天 {} px）",
        st.pct, st.err, st.sky_px
    );
    assert!(st.err < 6.0, "判天后误差还有 {:.1}% —— 这条修法应该把地面镜救回 3% 量级", st.err);
    assert!(
        (st.pct - 100.0).abs() < 5.0,
        "判天后均值 {:.1}% —— 它不该还系统性偏亮",
        st.pct
    );
    assert!(
        st.sky_px > st.n / 5,
        "判天只给了 {} px（{} 中）—— 判据没生效",
        st.sky_px,
        st.n
    );
}

/// 契约 64：**接缝在平滑的掠射地面上可见，在正对的墙面上不可见**。
///
/// 判据用"真值自己在该位置的梯度"当分母：地面镜混合 p95 ≈ 1.7× 真值 p95（可见），
/// 墙镜混合 p95 ≈ 0.8× 真值 p95（不可见）。所以"拼起来"这件事在掠射面上需要软过渡，
/// 在正对面上不需要 —— 这也是下一个待办（按机制权重混合）的依据。
#[test]
fn hybrid_seams_are_visible_on_grazing_mirrors_only() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::hybrid::measure_hybrid;
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::{capture_gi, MirrorPanels};
    use depth_contract::ssr::SsrParams;

    let (bmin, bmax) = room_box();
    let mut rows = Vec::new();
    for kind in [0u8, 1] {
        let (cam, s, env) = hybrid_rig_for(kind);
        let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &*env);
        let pc = if kind == 1 {
            Vec3::new(0.0, 1.20, 0.0)
        } else {
            Vec3::new(4.28, 1.60, 0.30)
        };
        let mut sh = probe_shade_of(&s, &*env);
        let (cube, _p) = capture_gi(&s, pc, 48, &mut *sh);
        let mut pan = MirrorPanels::new(120, 90);
        let mut sh2 = probe_shade_of(&s, &*env);
        let (rp, rn) = if kind == 1 {
            (0usize, Vec3::new(0.0, 1.0, 0.0))
        } else {
            (2usize, Vec3::new(-1.0, 0.0, 0.0))
        };
        let st = measure_hybrid(
            &cam,
            &s,
            &gi,
            &cube,
            pc,
            bmin,
            bmax,
            &mut *sh2,
            rp,
            rn,
            0.9,
            0.04,
            &SsrParams::default(),
            true,
            &mut pan,
        );
        println!(
            "[contract] {}：接缝 {} 处 p95 {:.4}（真值 {:.4}）",
            if kind == 1 { "地面镜" } else { "墙镜" },
            st.seams,
            st.seam_p95,
            st.truth_seam_p95
        );
        rows.push((st.seams, st.seam_p95, st.truth_seam_p95));
    }
    assert!(
        rows[1].0 > 40 && rows[1].1 > rows[1].2 * 1.3,
        "地面镜接缝不显著（{} 处，{:.4} vs 真值 {:.4}）—— 这条结论要改",
        rows[1].0,
        rows[1].1,
        rows[1].2
    );
    assert!(
        rows[0].0 > 100 && rows[0].1 < rows[0].2 * 1.2,
        "墙镜接缝反而明显（{} 处，{:.4} vs 真值 {:.4}）",
        rows[0].0,
        rows[0].1,
        rows[0].2
    );
}
// ---------------------------------------------------------------------------
// 第 18 格：混合器的软过渡
// ---------------------------------------------------------------------------

fn blend_rig() -> (
    depth_contract::scene::Camera,
    depth_contract::gi::GiScene,
    Box<dyn Fn(depth_contract::math::Vec3, depth_contract::math::Vec3) -> depth_contract::math::Vec3>,
) {
    let r = ssr_rig();
    (depth_contract::scene::base_camera(120, 90), r.s, r.env)
}

/// 契约 65：**1 px 的归一化卷积羽化，把掠射镜面的接缝压到真值梯度以下，且精度不降。**
///
/// 硬切 1.72×（可见）→ 羽化 1 px 0.43×（不可见），误差 3.3% → 3.2%。这是这一格最值钱的一条：
/// 软过渡不需要"模糊一片"，只需要在机制交界处做一次 1 px 的归一化卷积。
#[test]
fn one_px_feather_removes_the_grazing_seam_at_no_cost() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::hybrid::{measure_blend, SoftParams};
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::{capture_gi, MirrorPanels};
    use depth_contract::ssr::SsrParams;

    let (cam, s, env) = blend_rig();
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &*env);
    let pc = Vec3::new(0.0, 1.20, 0.0);
    let mut sh = probe_shade_of(&s, &*env);
    let (cube, _p) = capture_gi(&s, pc, 48, &mut *sh);
    let (bmin, bmax) = room_box();

    let mut hard = MirrorPanels::new(120, 90);
    let mut sh1 = probe_shade_of(&s, &*env);
    let h = measure_blend(
        &cam, &s, &gi, &cube, pc, bmin, bmax, &mut *sh1, 0, Vec3::new(0.0, 1.0, 0.0), 0.9, 0.04,
        &SsrParams::default(), true, &SoftParams::default(), &mut hard,
    );
    let mut soft = MirrorPanels::new(120, 90);
    let mut sh2 = probe_shade_of(&s, &*env);
    let sp = SoftParams { feather_px: 1.0, sky_band: 0.0 };
    let st = measure_blend(
        &cam, &s, &gi, &cube, pc, bmin, bmax, &mut *sh2, 0, Vec3::new(0.0, 1.0, 0.0), 0.9, 0.04,
        &SsrParams::default(), true, &sp, &mut soft,
    );
    println!(
        "[contract] 地面镜 硬切 {:.1}%/误差 {:.1}%/接缝 {:.2}× → 羽化1px {:.1}%/误差 {:.1}%/接缝 {:.2}×",
        h.pct, h.err, h.seam_p95 / h.truth_seam_p95,
        st.pct, st.err, st.seam_p95 / st.truth_seam_p95
    );
    assert!(
        st.seam_p95 < st.truth_seam_p95,
        "羽化 1 px 后接缝仍 {:.4} ≥ 真值 {:.4} —— 软过渡没生效",
        st.seam_p95,
        st.truth_seam_p95
    );
    assert!(
        st.err <= h.err + 0.3,
        "羽化 1 px 的误差 {:.1}% 比硬切 {:.1}% 高出超过 0.3 点 —— 它应该几乎免费",
        st.err,
        h.err
    );
}

/// 契约 66：**羽化半径是单调的"精度换平滑"旋钮**：1 → 2 → 3 px，误差单调升、接缝单调降。
///
/// 实测（地面镜）：1 px 3.2%/0.43×、2 px 3.7%/0.18×、3 px 4.3%/0.12×。
/// 上生产按判据选：接缝 ≤ 真值梯度即可停手，所以 **1 px** 是性价比最高的一档。
#[test]
fn feather_trades_error_for_smoothness_monotonically() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::hybrid::{measure_blend, SoftParams};
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::{capture_gi, MirrorPanels};
    use depth_contract::ssr::SsrParams;

    let (cam, s, env) = blend_rig();
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &*env);
    let pc = Vec3::new(0.0, 1.20, 0.0);
    let mut sh = probe_shade_of(&s, &*env);
    let (cube, _p) = capture_gi(&s, pc, 48, &mut *sh);
    let (bmin, bmax) = room_box();

    let mut rows = Vec::new();
    for f in [1.0f32, 2.0, 3.0] {
        let mut pan = MirrorPanels::new(120, 90);
        let mut sh2 = probe_shade_of(&s, &*env);
        let sp = SoftParams { feather_px: f, sky_band: 0.0 };
        let st = measure_blend(
            &cam, &s, &gi, &cube, pc, bmin, bmax, &mut *sh2, 0, Vec3::new(0.0, 1.0, 0.0), 0.9,
            0.04, &SsrParams::default(), true, &sp, &mut pan,
        );
        println!(
            "[contract] 羽化 {:.0}px：{:.1}% / 误差 {:.1}% / 接缝 {:.2}×",
            f, st.pct, st.err, st.seam_p95 / st.truth_seam_p95
        );
        rows.push((st.err, st.seam_p95 / st.truth_seam_p95));
    }
    assert!(
        rows[0].0 < rows[1].0 && rows[1].0 < rows[2].0,
        "误差没有随羽化半径单调上升：{:?}",
        rows
    );
    assert!(
        rows[0].1 > rows[1].1 && rows[1].1 > rows[2].1,
        "接缝没有随羽化半径单调下降：{:?}",
        rows
    );
}

/// 契约 67：**"地平线软混"对这类缝完全无效** —— 缝不在 `r.y ≈ 0` 上，而在"走满 vs 命中"之间。
///
/// 这是这一格第一个被自己的实验推翻的想法：sky_band 单独开，pct/误差/接缝三项一个都不动
/// （地面镜仍 1.72×）。留着它是因为它在**别的场景**（真天空与探针交界）可能有用，
/// 但在这台验证台上它是零收益 —— 别为它找理由。
#[test]
fn sky_band_alone_does_nothing_on_the_grazing_mirror() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::hybrid::{measure_blend, SoftParams};
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::{capture_gi, MirrorPanels};
    use depth_contract::ssr::SsrParams;

    let (cam, s, env) = blend_rig();
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &*env);
    let pc = Vec3::new(0.0, 1.20, 0.0);
    let mut sh = probe_shade_of(&s, &*env);
    let (cube, _p) = capture_gi(&s, pc, 48, &mut *sh);
    let (bmin, bmax) = room_box();

    let mut a = MirrorPanels::new(120, 90);
    let mut sh1 = probe_shade_of(&s, &*env);
    let hard = measure_blend(
        &cam, &s, &gi, &cube, pc, bmin, bmax, &mut *sh1, 0, Vec3::new(0.0, 1.0, 0.0), 0.9, 0.04,
        &SsrParams::default(), true, &SoftParams::default(), &mut a,
    );
    let mut b = MirrorPanels::new(120, 90);
    let mut sh2 = probe_shade_of(&s, &*env);
    let sp = SoftParams { feather_px: 0.0, sky_band: 0.05 };
    let band = measure_blend(
        &cam, &s, &gi, &cube, pc, bmin, bmax, &mut *sh2, 0, Vec3::new(0.0, 1.0, 0.0), 0.9, 0.04,
        &SsrParams::default(), true, &sp, &mut b,
    );
    println!(
        "[contract] 硬切 {:.2}%/接缝 {:.4} → 仅地平软混 {:.2}%/接缝 {:.4}",
        hard.err, hard.seam_p95, band.err, band.seam_p95
    );
    assert!(
        (band.err - hard.err).abs() < 0.2 && (band.seam_p95 - hard.seam_p95).abs() < 1e-4,
        "地平线软混意外改变了结果（误差 {:.2}%→{:.2}%，接缝 {:.4}→{:.4}）—— 这条负面结论要改",
        hard.err,
        band.err,
        hard.seam_p95,
        band.seam_p95
    );
}

// ---------------------------------------------------------------------------
// 第 19 格：粗糙度（GGX 锥采样）
// ---------------------------------------------------------------------------

fn rough_rig() -> (
    depth_contract::scene::Camera,
    depth_contract::gi::GiScene,
    Box<dyn Fn(depth_contract::math::Vec3, depth_contract::math::Vec3) -> depth_contract::math::Vec3>,
) {
    let r = ssr_rig();
    (depth_contract::scene::base_camera(96, 72), r.s, r.env)
}

/// 契约 68：**单射线的误差随粗糙度单调上涨，锥 16 把它压回一个可用的量级。**
///
/// 实测（地面镜，96×72，真值 32 spp）：rough 0.10 单射线 2.9% → 0.50 单射线 40.0%；
/// 同两档锥 16 是 1.6% / 6.7%。所以"反射一条射线"只对清漆级粗糙度（≤0.15）成立，
/// 金属底漆（0.2–0.4）上不成立 —— 这一条是给材质表用的。
#[test]
fn single_ray_roughness_error_grows_and_cone_tames_it() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::MirrorPanels;
    use depth_contract::rough::measure_rough;

    let (cam, s, env) = rough_rig();
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &*env);
    let mut errs = Vec::new();
    for r in [0.10f32, 0.50] {
        let mut pan = MirrorPanels::new(96, 72);
        let mut sh = probe_shade_of(&s, &*env);
        let approx = [(0.0f32, 1usize), (r, 16)];
        let (st, _t) = measure_rough(
            &cam, &s, &gi, 0, Vec3::new(0.0, 1.0, 0.0), 0.9, 0.04, r, 32, &approx, 11, &mut sh,
            &mut pan,
        );
        println!(
            "[contract] rough {:.2}：单射线 {:.1}%（pct {:.1}%）/ 锥16 {:.1}%",
            r, st[0].err, st[0].pct, st[1].err
        );
        errs.push((st[0].err, st[1].err, st[0].pct));
    }
    assert!(
        errs[1].0 > errs[0].0 * 3.0,
        "单射线的误差没有随粗糙度显著变差：{:.1}% → {:.1}%",
        errs[0].0,
        errs[1].0
    );
    assert!(
        errs[1].1 < errs[1].0 / 3.0,
        "锥 16 在 rough=0.5 时没有把误差压到单射线的 1/3 以下：{:.1}% vs {:.1}%",
        errs[1].1,
        errs[1].0
    );
}

/// 契约 69：**粗糙表面的主要损失是"分布"不是"能量"：锥采样保持无偏总量，单射线连能量都丢。**
///
/// rough=0.5 时单射线总量只剩 64.3%（其余被采到暗处），锥 8/16 仍是 100.0%/99.9%。
/// 这条决定了工程做法：粗糙度**不能靠调亮度**补，必须真的去积那个锥。
#[test]
fn cone_keeps_energy_while_single_ray_loses_it() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::MirrorPanels;
    use depth_contract::rough::measure_rough;

    let (cam, s, env) = rough_rig();
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &*env);
    let mut pan = MirrorPanels::new(96, 72);
    let mut sh = probe_shade_of(&s, &*env);
    let approx = [(0.0f32, 1usize), (0.5f32, 8)];
    let (st, _t) = measure_rough(
        &cam, &s, &gi, 0, Vec3::new(0.0, 1.0, 0.0), 0.9, 0.04, 0.5, 32, &approx, 11, &mut sh,
        &mut pan,
    );
    println!(
        "[contract] rough 0.50：单射线总量 {:.1}% / 锥8 总量 {:.1}%",
        st[0].pct, st[1].pct
    );
    assert!(
        st[1].pct > 97.0 && st[1].pct < 103.0,
        "锥 8 的总量比跑出了 [{:.1}%] —— 它应当是无偏的",
        st[1].pct
    );
    assert!(
        st[0].pct < 85.0,
        "单射线在 rough=0.5 的总量还有 {:.1}%，与实测不符（应明显丢能量）",
        st[0].pct
    );
}

/// 契约 70：**锥采样成本正比于样本数**（8 → 16 约 2×），所以"多采几根"是线性付费的。
///
/// 实测 160×120：单射线 11 ms、锥 8 约 100 ms、锥 16 约 200 ms。
/// 这条把"上生产用几根"变成一个明确的预算问题，而不是拍脑袋。
#[test]
fn cone_cost_scales_with_sample_count() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::MirrorPanels;
    use depth_contract::rough::measure_rough;

    let (cam, s, env) = rough_rig();
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &*env);
    let mut pan = MirrorPanels::new(96, 72);
    let mut sh = probe_shade_of(&s, &*env);
    let approx = [(0.35f32, 8usize), (0.35f32, 16)];
    let (st, _t) = measure_rough(
        &cam, &s, &gi, 0, Vec3::new(0.0, 1.0, 0.0), 0.9, 0.04, 0.35, 32, &approx, 11, &mut sh,
        &mut pan,
    );
    let ratio = st[1].ms / st[0].ms.max(1e-6);
    println!(
        "[contract] 锥8 {:.0} ms / 锥16 {:.0} ms = {:.2}×",
        st[0].ms, st[1].ms, ratio
    );
    assert!(
        // 1.5–2.6 是空载下的实测区间；全量跑（多进程/缓存竞争）时会被拉宽，故放宽到 1.2–3.0，
        // 仍然钉住"不是与样本数无关的常数开销"这一条。
        ratio > 1.2 && ratio < 3.0,
        "16 样本的耗时是 8 样本的 {:.2}×，不是线性付费 —— 采样循环里有与样本数无关的开销",
        ratio
    );
}

// ---------------------------------------------------------------------------
// 第 20 格：粗糙表面上的机制拼接
// ---------------------------------------------------------------------------

/// 契约 71：**粗糙表面上锥采样才救得回精度**：rough=0.4 时 8 根把镜面单射线的误差砍掉三成以上。
///
/// 实测（地面镜，160×120，真值 GGX 32 spp）：38.0% → 26.3%。
/// 代价是 8× SSR（14 → 120 ms）。这条决定了"粗糙度一开，混合器就不能只追一条反射线"。
#[test]
fn cone_beats_single_ray_on_a_rough_hybrid() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::hybrid::{measure_rough_mix, MixParams};
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::{capture_gi, MirrorPanels};
    use depth_contract::ssr::SsrParams;

    let (cam, s, env) = rough_rig();
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &*env);
    let pc = Vec3::new(0.0, 1.20, 0.0);
    let mut sh = probe_shade_of(&s, &*env);
    let (cube, _p) = capture_gi(&s, pc, 32, &mut *sh);
    let (bmin, bmax) = room_box();

    let mut sh1 = probe_shade_of(&s, &*env);
    let mut a = MirrorPanels::new(96, 72);
    let mut m1 = MixParams::default();
    m1.rough = 0.40;
    m1.cone = 1;
    m1.feather_px = 1.0;
    m1.truth_cone = 16;
    let st1 = measure_rough_mix(
        &cam, &s, &gi, &cube, pc, bmin, bmax, &mut *sh1, 0, Vec3::new(0.0, 1.0, 0.0), 0.9, 0.04,
        &SsrParams::default(), &m1, &mut a,
    );

    let mut sh2 = probe_shade_of(&s, &*env);
    let mut b = MirrorPanels::new(96, 72);
    let mut m8 = m1;
    m8.cone = 8;
    let st8 = measure_rough_mix(
        &cam, &s, &gi, &cube, pc, bmin, bmax, &mut *sh2, 0, Vec3::new(0.0, 1.0, 0.0), 0.9, 0.04,
        &SsrParams::default(), &m8, &mut b,
    );
    println!(
        "[contract] rough 0.40：镜面+1px {:.1}%（{:.0} ms）→ 锥8+1px {:.1}%（{:.0} ms）",
        st1.err, st1.ms, st8.err, st8.ms
    );
    assert!(
        st8.err < st1.err * 0.85,
        "锥 8 没把粗糙混合器的误差砍下来：{:.1}% vs {:.1}%",
        st8.err,
        st1.err
    );
}

/// 契约 72：**锥采样自带的连续覆盖率（`frac = 命中数/K`）比二值掩码更保值**：
/// rough=0.4 时总量 96.7% vs 92.9%，接缝 1.55× vs 2.41×，误差基本相同。
///
/// 也就是说："免费 alpha"买的是能量与接缝，不是逐像素精度。
#[test]
fn fractional_coverage_beats_binary_mask_on_energy_and_seam() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::hybrid::{measure_rough_mix, MixParams};
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::{capture_gi, MirrorPanels};
    use depth_contract::ssr::SsrParams;

    let (cam, s, env) = rough_rig();
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &*env);
    let pc = Vec3::new(0.0, 1.20, 0.0);
    let mut sh = probe_shade_of(&s, &*env);
    let (cube, _p) = capture_gi(&s, pc, 32, &mut *sh);
    let (bmin, bmax) = room_box();

    let mut base = MixParams::default();
    base.rough = 0.40;
    base.cone = 8;
    base.feather_px = 1.0;
    base.truth_cone = 16;

    let mut sh1 = probe_shade_of(&s, &*env);
    let mut a = MirrorPanels::new(96, 72);
    let cont = measure_rough_mix(
        &cam, &s, &gi, &cube, pc, bmin, bmax, &mut *sh1, 0, Vec3::new(0.0, 1.0, 0.0), 0.9, 0.04,
        &SsrParams::default(), &base, &mut a,
    );

    let mut sh2 = probe_shade_of(&s, &*env);
    let mut b = MirrorPanels::new(96, 72);
    let mut bin = base;
    bin.binary_mask = true;
    let stb = measure_rough_mix(
        &cam, &s, &gi, &cube, pc, bmin, bmax, &mut *sh2, 0, Vec3::new(0.0, 1.0, 0.0), 0.9, 0.04,
        &SsrParams::default(), &bin, &mut b,
    );
    let rc = cont.seam_p95 / cont.truth_seam_p95.max(1e-9);
    let rb = stb.seam_p95 / stb.truth_seam_p95.max(1e-9);
    println!(
        "[contract] 连续覆盖率 {:.1}% / 接缝 {:.2}× ；二值 {:.1}% / 接缝 {:.2}×",
        cont.pct, rc, stb.pct, rb
    );
    assert!(
        cont.pct > stb.pct + 1.5,
        "连续覆盖率的总量优势没了：{:.1}% vs {:.1}%",
        cont.pct,
        stb.pct
    );
    assert!(
        rc < rb,
        "连续覆盖率的接缝反而更差：{:.2}× vs {:.2}×",
        rc,
        rb
    );
}

/// 契约 73：**锥的成本线性，且真值与近似要分开计时** —— 8 根的近似成本约是 4 根的 2 倍。
///
/// 实测（160×120）：镜面 14 ms / 锥4 55–60 ms / 锥8 105–120 ms（每根约 13–15 ms）。
#[test]
fn cone_cost_is_linear_and_timed_separately() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::hybrid::{measure_rough_mix, MixParams};
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::{capture_gi, MirrorPanels};
    use depth_contract::ssr::SsrParams;

    let (cam, s, env) = rough_rig();
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &*env);
    let pc = Vec3::new(0.0, 1.20, 0.0);
    let mut sh = probe_shade_of(&s, &*env);
    let (cube, _p) = capture_gi(&s, pc, 32, &mut *sh);
    let (bmin, bmax) = room_box();

    let mut base = MixParams::default();
    base.rough = 0.0;
    base.cone = 4;
    base.feather_px = 0.0;
    base.truth_cone = 8;

    let mut sh1 = probe_shade_of(&s, &*env);
    let mut a = MirrorPanels::new(96, 72);
    let c4 = measure_rough_mix(
        &cam, &s, &gi, &cube, pc, bmin, bmax, &mut *sh1, 0, Vec3::new(0.0, 1.0, 0.0), 0.9, 0.04,
        &SsrParams::default(), &base, &mut a,
    );
    let mut sh2 = probe_shade_of(&s, &*env);
    let mut b = MirrorPanels::new(96, 72);
    let mut m8 = base;
    m8.cone = 8;
    let c8 = measure_rough_mix(
        &cam, &s, &gi, &cube, pc, bmin, bmax, &mut *sh2, 0, Vec3::new(0.0, 1.0, 0.0), 0.9, 0.04,
        &SsrParams::default(), &m8, &mut b,
    );
    let ratio = c8.ms / c4.ms.max(1e-6);
    println!(
        "[contract] 锥4 {:.0} ms / 锥8 {:.0} ms = {:.2}×（真值 {:.0}/{:.0} ms 已分开计）",
        c4.ms, c8.ms, ratio, c4.truth_ms, c8.truth_ms
    );
    assert!(
        ratio > 1.2 && ratio < 3.2,
        "8 根的近似成本是 4 根的 {:.2}×，不是线性付费",
        ratio
    );
}

// ---------------------------------------------------------------------------
// 第 21 格：粗糙面上"更大的羽化 σ"是错的方向
// ---------------------------------------------------------------------------

fn mix_rig() -> (
    depth_contract::scene::Camera,
    depth_contract::gi::GiScene,
    Box<dyn Fn(depth_contract::math::Vec3, depth_contract::math::Vec3) -> depth_contract::math::Vec3>,
) {
    let r = ssr_rig();
    (depth_contract::scene::base_camera(96, 72), r.s, r.env)
}

fn mix_params(cone: usize, feather: f32, gain: f32) -> depth_contract::hybrid::MixParams {
    let mut m = depth_contract::hybrid::MixParams::default();
    m.rough = 0.40;
    m.cone = cone;
    m.feather_px = feather;
    m.truth_cone = 16;
    m.sigma_gain = gain;
    m.sigma_max = 8.0;
    m
}

/// 契约 74：**把羽化半径从 1 px 加到 8 px，接缝不但没被压下去，反而更差。**
///
/// 实测（地面镜，rough=0.4）：1 px 1.54× → 2 px 1.58× → 4 px 1.58× → 8 px 1.67×，误差同时 26.0% → 26.5%。
/// 这条钉住的不是"某个参数最优"，而是**诊断**：那条缝是"SSR 与探针两个估计器的系统性偏差"，
/// 低通滤波只能把偏差摊开，不能把它消掉 —— 加权之后两侧都更脏。
#[test]
fn more_blur_makes_the_rough_seam_worse() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::hybrid::measure_rough_mix;
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::{capture_gi, MirrorPanels};
    use depth_contract::ssr::SsrParams;

    let (cam, s, env) = mix_rig();
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &*env);
    let pc = Vec3::new(0.0, 1.20, 0.0);
    let mut sh = probe_shade_of(&s, &*env);
    let (cube, _p) = capture_gi(&s, pc, 32, &mut *sh);
    let (bmin, bmax) = room_box();

    let mut rows = Vec::new();
    for f in [1.0f32, 8.0] {
        let mut pan = MirrorPanels::new(96, 72);
        let mut sh2 = probe_shade_of(&s, &*env);
        let m = mix_params(8, f, 0.0);
        let st = measure_rough_mix(
            &cam, &s, &gi, &cube, pc, bmin, bmax, &mut *sh2, 0, Vec3::new(0.0, 1.0, 0.0), 0.9,
            0.04, &SsrParams::default(), &m, &mut pan,
        );
        let r = st.seam_p95 / st.truth_seam_p95.max(1e-9);
        println!("[contract] 常数羽化 {:.0}px：{:.1}% / 接缝 {:.2}×", f, st.err, r);
        rows.push((st.err, r));
    }
    assert!(
        rows[1].1 > rows[0].1 * 1.03,
        "8 px 的接缝没有比 1 px 更差（{:.2}× vs {:.2}×）—— 这条诊断要重写",
        rows[1].1,
        rows[0].1
    );
    assert!(
        rows[1].0 >= rows[0].0 - 0.2,
        "8 px 的误差反而明显更低（{:.1}% vs {:.1}%）—— 与实测不符",
        rows[1].0,
        rows[0].0
    );
}

/// 契约 75：**自适应 σ（σ ∝ rough·tanθ）没有收益**：rough=0.2 时与常数 1 px 打平（0.51× vs 0.52×），
/// rough=0.4 时还略差（1.61× vs 1.54×）；×4 那档在 0.2 上直接变差（0.62×）。
///
/// 第 20 格把"σ 随锥角扩"当成留给下一格的解法，这一格把它否掉了 —— 记在这里，别再试。
#[test]
fn adaptive_sigma_buys_nothing() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::hybrid::measure_rough_mix;
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::{capture_gi, MirrorPanels};
    use depth_contract::ssr::SsrParams;

    let (cam, s, env) = mix_rig();
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &*env);
    let pc = Vec3::new(0.0, 1.20, 0.0);
    let mut sh = probe_shade_of(&s, &*env);
    let (cube, _p) = capture_gi(&s, pc, 32, &mut *sh);
    let (bmin, bmax) = room_box();

    let mut m = mix_params(8, 1.0, 0.0);
    m.rough = 0.20;
    let mut pan = MirrorPanels::new(96, 72);
    let mut sh1 = probe_shade_of(&s, &*env);
    let c1 = measure_rough_mix(
        &cam, &s, &gi, &cube, pc, bmin, bmax, &mut *sh1, 0, Vec3::new(0.0, 1.0, 0.0), 0.9, 0.04,
        &SsrParams::default(), &m, &mut pan,
    );
    let mut m2 = m;
    m2.sigma_gain = 1.0;
    let mut pan2 = MirrorPanels::new(96, 72);
    let mut sh2 = probe_shade_of(&s, &*env);
    let a1 = measure_rough_mix(
        &cam, &s, &gi, &cube, pc, bmin, bmax, &mut *sh2, 0, Vec3::new(0.0, 1.0, 0.0), 0.9, 0.04,
        &SsrParams::default(), &m2, &mut pan2,
    );
    let rc = c1.seam_p95 / c1.truth_seam_p95.max(1e-9);
    let ra = a1.seam_p95 / a1.truth_seam_p95.max(1e-9);
    println!(
        "[contract] rough 0.20：常数1px {:.2}× / 自适应x1 {:.2}×（σ {:.2} px）",
        rc, ra, a1.sigma_mean
    );
    assert!(
        (ra - rc).abs() < 0.08,
        "自适应 σ 与常数 1 px 的差距超出噪声（{:.2}× vs {:.2}×）",
        ra,
        rc
    );
    assert!(
        a1.sigma_mean > 1.2,
        "自适应 σ 的平均半径只有 {:.2} px —— 它根本没张开，这个对照没有意义",
        a1.sigma_mean
    );
}

// ---------------------------------------------------------------------------
// 第 22 格：降偏差 —— 提探针分辨率没用，平面接管能治缝但要付能量
// ---------------------------------------------------------------------------

/// 契约 76：**把探针从 48² 提到 96² 不降偏差**：接缝仍是 1.54×，误差 26.0% → 25.8%。
///
/// 偏差不是"探针不够细"，而是掠射下视差盒投影本身失效 —— 更细的探针只是更细地错。
#[test]
fn finer_probe_does_not_reduce_the_rough_seam() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::hybrid::measure_rough_mix;
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::{capture_gi, MirrorPanels};
    use depth_contract::ssr::SsrParams;

    let (cam, s, env) = mix_rig();
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &*env);
    let pc = Vec3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = room_box();
    let m = mix_params(8, 1.0, 0.0);

    let mut rows = Vec::new();
    for res in [48usize, 96] {
        let mut sh1 = probe_shade_of(&s, &*env);
        let (cube, _p) = capture_gi(&s, pc, res, &mut *sh1);
        let mut pan = MirrorPanels::new(96, 72);
        let mut sh2 = probe_shade_of(&s, &*env);
        let st = measure_rough_mix(
            &cam, &s, &gi, &cube, pc, bmin, bmax, &mut *sh2, 0, Vec3::new(0.0, 1.0, 0.0), 0.9,
            0.04, &SsrParams::default(), &m, &mut pan,
        );
        let r = st.seam_p95 / st.truth_seam_p95.max(1e-9);
        println!("[contract] 探针 {res}²：{:.1}% / 接缝 {:.2}×", st.err, r);
        rows.push((st.err, r));
    }
    assert!(
        (rows[1].1 - rows[0].1).abs() < 0.15,
        "96² 把接缝改动了 {:.2}× —— 与实测（分辨率不降偏差）不符",
        (rows[1].1 - rows[0].1).abs()
    );
    assert!(
        rows[1].0 > rows[0].0 - 1.5,
        "96² 把误差降了 {:.1} 个点 —— 与实测不符",
        rows[0].0 - rows[1].0
    );
}

/// 契约 77：**平面反射接管 miss 能把 rough=0.4 的缝压到 ≤1×**（垂直翻 0.35×、水平翻 1.07×），
/// 代价是误差从 26.0% 涨到 38.7%（能量只剩 65%）。"治缝"与"治能量"是两件事。
#[test]
fn planar_takeover_heals_the_seam_but_costs_energy() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::hybrid::{measure_rough_mix, measure_rough_mix_fb};
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::ssr::SsrParams;

    let (cam, s, env) = mix_rig();
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &*env);
    let pc = Vec3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = room_box();
    let p0 = Vec3::new(0.0, 0.0, 0.0);
    let pn = Vec3::new(0.0, 1.0, 0.0);
    let m = mix_params(8, 1.0, 0.0);

    let mut sh1 = probe_shade_of(&s, &*env);
    let (cube, _p) = capture_gi(&s, pc, 48, &mut *sh1);
    let mut pan = MirrorPanels::new(96, 72);
    let mut sh2 = probe_shade_of(&s, &*env);
    let base = measure_rough_mix(
        &cam, &s, &gi, &cube, pc, bmin, bmax, &mut *sh2, 0, pn, 0.9, 0.04,
        &SsrParams::default(), &m, &mut pan,
    );

    let mut shv = probe_shade_of(&s, &*env);
    let (pv, _ms, _sk) = planar_view_flip(&cam, &s, p0, pn, &mut *shv, 2);
    let mut pan2 = MirrorPanels::new(96, 72);
    let mut sh3 = probe_shade_of(&s, &*env);
    let mut mp = mix_params(8, 1.0, 0.0);
    mp.fb = depth_contract::hybrid::Fb::Planar;
    let st = measure_rough_mix_fb(
        &cam, &s, &gi, &cube, pc, bmin, bmax, &mut *sh3, 0, pn, 0.9, 0.04,
        &SsrParams::default(), &mp, Some(&pv), None, &mut pan2,
    );
    let rb = base.seam_p95 / base.truth_seam_p95.max(1e-9);
    let rp = st.seam_p95 / st.truth_seam_p95.max(1e-9);
    println!(
        "[contract] 探针 {:.1}% / {:.2}× vs 平面接管 {:.1}%（能量 {:.0}%）/ {:.2}×",
        base.err, rb, st.err, st.pct, rp
    );
    assert!(
        rp < 1.0 && rp < rb * 0.6,
        "平面接管没有把缝压到 1× 以下（{:.2}× vs 探针 {:.2}×）",
        rp, rb
    );
    assert!(
        st.err > base.err + 8.0,
        "平面接管的误差没有明显变差（{:.1}% vs {:.1}%）—— 与实测不符",
        st.err,
        base.err
    );
    assert!(st.pct < 75.0, "平面接管能量 {:.1}%，没有亏空", st.pct);
}

/// 契约 78：**换索引方向只改缝、不改能量**：恒等 / 水平翻 / 垂直翻 的 pct 是 72.2 / 67.8 / 65.2%，
/// 全在 65–72%，而接缝从 0.66× 变到 0.35×。⇒ 平面接管的能量亏空不是对齐问题，是指代问题。
#[test]
fn planar_energy_deficit_is_not_an_alignment_issue() {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::hybrid::{measure_rough_mix_fb, Fb};
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::ssr::SsrParams;

    let (cam, s, env) = mix_rig();
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &*env);
    let pc = Vec3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = room_box();
    let p0 = Vec3::new(0.0, 0.0, 0.0);
    let pn = Vec3::new(0.0, 1.0, 0.0);
    let mut sh1 = probe_shade_of(&s, &*env);
    let (cube, _p) = capture_gi(&s, pc, 48, &mut *sh1);
    let mut mp = mix_params(8, 1.0, 0.0);
    mp.fb = Fb::Planar;

    let mut rows = Vec::new();
    for flip in [0u8, 1, 2] {
        let mut shv = probe_shade_of(&s, &*env);
        let (pv, _ms, _sk) = planar_view_flip(&cam, &s, p0, pn, &mut *shv, flip);
        let mut pan = MirrorPanels::new(96, 72);
        let mut sh3 = probe_shade_of(&s, &*env);
        let st = measure_rough_mix_fb(
            &cam, &s, &gi, &cube, pc, bmin, bmax, &mut *sh3, 0, pn, 0.9, 0.04,
            &SsrParams::default(), &mp, Some(&pv), None, &mut pan,
        );
        let r = st.seam_p95 / st.truth_seam_p95.max(1e-9);
        println!("[contract] 索引 {flip}：能量 {:.1}% / 接缝 {:.2}×", st.pct, r);
        rows.push((st.pct, r));
    }
    for (pct, _) in &rows {
        assert!(*pct < 80.0, "某档索引能量 {:.1}%，亏空消失 —— 结论要改", pct);
    }
    let spread = rows.iter().map(|x| x.1).fold(0.0f64, f64::max)
        - rows.iter().map(|x| x.1).fold(9.0f64, f64::min);
    assert!(
        spread > 0.25,
        "三种索引的接缝只差 {:.2}× —— 索引方向没有起作用",
        spread
    );
}

// ---------------------------------------------------------------------------
// 第 23 格：按粗糙度分工 —— 交接点在 rough ≈ 0.15–0.20
// ---------------------------------------------------------------------------

fn rbal_arm(
    r: f32,
    planar_w: f32,
    use_planar: bool,
) -> (f64, f64, f64) {
    use depth_contract::gi::{render_gi_env, GiMode};
    use depth_contract::hybrid::{measure_rough_mix, measure_rough_mix_fb};
    use depth_contract::math::Vec3;
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::ssr::SsrParams;

    let (cam, s, env) = mix_rig();
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &*env);
    let pc = Vec3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = room_box();
    let pn = Vec3::new(0.0, 1.0, 0.0);
    let mut sh1 = probe_shade_of(&s, &*env);
    let (cube, _p) = capture_gi(&s, pc, 48, &mut *sh1);

    let mut m = mix_params(8, 1.0, 0.0);
    m.rough = r;
    m.planar_w = planar_w;
    let mut pan = MirrorPanels::new(96, 72);
    let mut sh = probe_shade_of(&s, &*env);
    let st = if use_planar {
        let mut shv = probe_shade_of(&s, &*env);
        let (pv, _ms, _sk) = planar_view_flip(&cam, &s, Vec3::new(0.0, 0.0, 0.0), pn, &mut *shv, 2);
        if planar_w >= 1.0 {
            m.fb = depth_contract::hybrid::Fb::Planar;
        } else {
            // 部分权重走"探针 + 掺平面"的混合路径（fb 留在 Probe，判天开着）
            m.sky_if_up = true;
        }
        measure_rough_mix_fb(
            &cam, &s, &gi, &cube, pc, bmin, bmax, &mut *sh, 0, pn, 0.9, 0.04,
            &SsrParams::default(), &m, Some(&pv), None, &mut pan,
        )
    } else {
        m.sky_if_up = true;
        measure_rough_mix(
            &cam, &s, &gi, &cube, pc, bmin, bmax, &mut *sh, 0, pn, 0.9, 0.04,
            &SsrParams::default(), &m, &mut pan,
        )
    };
    (st.err, st.pct, st.seam_p95 / st.truth_seam_p95.max(1e-9))
}

/// 契约 79：**交接点在 rough ≈ 0.15–0.20**：0.15 上平面接管误差更低（9.4% vs 10.0%），
/// 0.20 上探针反超（12.8% vs 13.6%），0.40 上差距拉到 12.9 个点（26.0% vs 38.9%）。
#[test]
fn planar_and_probe_hand_over_at_rough_015() {
    let (e15p, _p15p, s15p) = rbal_arm(0.15, 1.0, true);
    let (e15n, _p15n, s15n) = rbal_arm(0.15, 0.0, false);
    let (e20p, _p20p, s20p) = rbal_arm(0.20, 1.0, true);
    let (e20n, _p20n, s20n) = rbal_arm(0.20, 0.0, false);
    let (e40p, _p40p, s40p) = rbal_arm(0.40, 1.0, true);
    let (e40n, _p40n, s40n) = rbal_arm(0.40, 0.0, false);
    println!("[contract] rough .15 平面 {e15p:.1}% / 接缝 {s15p:.2}×；探针 {e15n:.1}% / {s15n:.2}×");
    println!("[contract] rough .20 平面 {e20p:.1}% / 接缝 {s20p:.2}×；探针 {e20n:.1}% / {s20n:.2}×");
    println!("[contract] rough .40 平面 {e40p:.1}% / 接缝 {s40p:.2}×；探针 {e40n:.1}% / {s40n:.2}×");
    assert!(e15p < e15n, "0.15 上平面没有更准（{e15p:.1}% vs {e15n:.1}%）");
    assert!(e20p > e20n, "0.20 上探针没有反超（{e20p:.1}% vs {e20n:.1}%）");
    assert!(e40p > e40n + 8.0, "0.40 上差距没有拉开（{e40p:.1}% vs {e40n:.1}%）");
}

/// 契约 80：**接缝是平面接管的强项，全程都比探针低**：rough .40 上 0.35× vs 1.54×，
/// 而且这是唯一一档探针破 1× 的工况。⇒ "按粗糙度分工"的分界线只能按**误差**划，不能按缝划。
#[test]
fn planar_wins_the_seam_at_every_roughness() {
    let (_e1, _p1, s1) = rbal_arm(0.15, 1.0, true);
    let (_e2, _p2, s2) = rbal_arm(0.15, 0.0, false);
    let (_e3, _p3, s3) = rbal_arm(0.40, 1.0, true);
    let (_e4, _p4, s4) = rbal_arm(0.40, 0.0, false);
    println!("[contract] 接缝：.15 平面 {s1:.2}× vs 探针 {s2:.2}×；.40 平面 {s3:.2}× vs 探针 {s4:.2}×");
    assert!(s1 <= s2 + 0.02, "0.15 上平面接缝没有更好（{s1:.2}× vs {s2:.2}×）");
    assert!(s3 < s4 * 0.5, "0.40 上平面接缝没有明显更好（{s3:.2}× vs {s4:.2}×）");
    assert!(s4 > 1.0, "探针在 0.40 上的接缝没有破 1×（{s4:.2}×）");
}

/// 契约 81：**"两头都要"不存在**：在 rough=0.40 上掺 50% 平面视图能把接缝压到 ≤1×（0.83×），
/// 但误差从 26.0% 涨到 30.1%、能量从 96.1% 掉到 80.5%。缝每降 0.1× 大约付 1 个点误差。
#[test]
fn blending_in_planar_is_not_a_free_lunch() {
    let (e0, p0, s0) = rbal_arm(0.40, 0.0, false);
    let (eh, ph, sh) = rbal_arm(0.40, 0.5, true);
    println!("[contract] 0.40 w=0：{e0:.1}% / {p0:.1}% / {s0:.2}×；w=50%：{eh:.1}% / {ph:.1}% / {sh:.2}×");
    assert!(sh < 1.0 && sh < s0, "掺一半平面没有把缝压到 1× 以下（{sh:.2}× vs {s0:.2}×）");
    assert!(eh > e0 + 2.0, "掺一半平面的误差没有变差（{eh:.1}% vs {e0:.1}%）");
    assert!(ph < p0 - 10.0, "掺一半平面的能量没有掉（{ph:.1}% vs {p0:.1}%）");
}

// ---------------------------------------------------------------------------
// 第 24 格：材质边界 —— 缝会藏在真边里，危险的是"太平滑"
// ---------------------------------------------------------------------------

fn mat_arm(band: usize, fb: &str, auto: bool) -> (f64, f64, f64, f64, f64) {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_fb, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;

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
    let env = |p: Vec3, n: Vec3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let shade = |q: Vec3, nq: Vec3, prim: usize, rng: &mut Rng| -> Vec3 {
        let alb = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        Vec3::new(
            alb.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            alb.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            alb.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| Vec3::new(0.0, 0.0, 0.0));
    let pc = Vec3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = room_box();
    let pn = Vec3::new(0.0, 1.0, 0.0);
    let mut sh1 = shade;
    let (cube, _p) = capture_gi(&s, pc, 48, &mut sh1);
    let mut shv = shade;
    let (pv, _ms, _sk) = planar_view_flip(&cam, &s, Vec3::new(0.0, 0.0, 0.0), pn, &mut shv, 2);

    let mid = BW / 2;
    let mut map = vec![0.0f32; BW * BH];
    for y in 0..BH {
        for x in 0..BW {
            let t = if band == 0 {
                if x < mid { 0.0 } else { 1.0 }
            } else {
                let half = band as f32 * 0.5;
                (((x as f32 + 0.5 - mid as f32) + half) / band as f32).clamp(0.0, 1.0)
            };
            let sm = t * t * (3.0 - 2.0 * t);
            map[y * BW + x] = 0.10 + 0.30 * sm;
        }
    }

    let mut m = MixParams::default();
    m.rough = 0.10;
    m.cone = 8;
    m.feather_px = 1.0;
    m.truth_cone = 16;
    m.sky_if_up = true;
    m.auto_w = auto;
    m.planar_w = if fb == "平面" { 1.0 } else { 0.0 };
    if fb == "平面" {
        m.fb = depth_contract::hybrid::Fb::Planar;
    }
    let mut pan = MirrorPanels::new(BW, BH);
    let mut sh2 = shade;
    let st = measure_rough_mix_fb(
        &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh2, 0, pn, 0.9, 0.04,
        &SsrParams::default(), &m, Some(&pv), Some(&map), &mut pan,
    );

    let mut sp = Vec::new();
    let mut stp = Vec::new();
    for y in 0..BH {
        let a = y * BW + mid - 1;
        let b = y * BW + mid;
        if gi.prim[a] == 0 && gi.prim[b] == 0 {
            sp.push((luma(pan.par[a]) - luma(pan.par[b])).abs());
            stp.push((luma(pan.truth[a]) - luma(pan.truth[b])).abs());
        }
    }
    let p95 = |v: &mut Vec<f32>| -> f64 {
        if v.is_empty() {
            return 0.0;
        }
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v[((v.len() as f32 * 0.95) as usize).min(v.len() - 1)] as f64
    };
    let (a, b) = (p95(&mut sp), p95(&mut stp));
    (st.err, st.pct, st.seam_p95 / st.truth_seam_p95.max(1e-9), a, b)
}

/// 契约 82：**平面全接管会把真实的材质边界抹掉**：边界阶跃只剩真值的 15%
/// （0.0007 vs 0.0046），探针是 122%（0.0056）。过度平滑不是"更干净"，是"少了一个真实特征"。
#[test]
fn planar_takeover_erases_the_real_material_edge() {
    let (_ep, _pp, _rp, sp_planar, st) = mat_arm(0, "平面", false);
    let (_en, _pn, _rn, sp_probe, _st2) = mat_arm(0, "探针", false);
    println!("[contract] 材质阶跃：平面 {sp_planar:.4} / 探针 {sp_probe:.4} / 真值 {st:.4}");
    assert!(
        sp_planar < st * 0.35,
        "平面接管没有把边界抹平（{sp_planar:.4} vs 真值 {st:.4}）"
    );
    assert!(
        sp_probe > st * 0.9,
        "探针反而把边界抹平了（{sp_probe:.4} vs 真值 {st:.4}）"
    );
}

/// 契约 83：**硬切 auto_w 不会新增可见缝 —— 机制切换正好藏在真边里**：
/// 边界阶跃与纯探针一致（差 <10%），全局接缝比也一致（1.14× vs 1.14×）。
#[test]
fn hard_cut_auto_weight_hides_the_switch_in_the_real_edge() {
    let (ea, _pa, ra, spa, _sta) = mat_arm(0, "混合", true);
    let (en, _pn, rn, spn, _stn) = mat_arm(0, "探针", false);
    println!("[contract] 硬切 auto_w {ea:.1}% / {ra:.2}× / 阶跃 {spa:.4}；纯探针 {en:.1}% / {rn:.2}× / 阶跃 {spn:.4}");
    assert!((spa - spn).abs() < spn * 0.12, "auto_w 在边界上多出了台阶");
    assert!((ra - rn).abs() < 0.15, "auto_w 的接缝比与纯探针差得太多（{ra:.2}× vs {rn:.2}×）");
}

/// 契约 84：**16 px 过渡带不是可靠手段 —— 换一套机位就翻号。**
///
/// 主跑道（160×120、探针栅格 128²、太阳 1 spp）上 1.14× → 0.95×（−17%）；本测试机位 0.96× → 1.01×（+5%）。
/// 带**不增加误差**（15.2% 原样），但它治不治缝取决于「机制缝是否与材质缝重合」，不是参数本身的性质。
#[test]
fn the_transition_band_is_unstable_across_cameras() {
    let (e0, _p0, r0, _s0, _t0) = mat_arm(0, "混合", true);
    let (e1, _p1, r1, _s1, _t1) = mat_arm(16, "混合", true);
    println!("[contract] 硬切 {e0:.1}% / {r0:.2}×；带16 {e1:.1}% / {r1:.2}×");
    assert!(
        (r1 - r0).abs() < 0.12,
        "过渡带在这个机位上改变了 {:.2}× —— 与「收益是噪声级」不符",
        (r1 - r0).abs()
    );
    assert!(e1 <= e0 + 0.5, "过渡带让误差明显变差（{e1:.1}% vs {e0:.1}%）");
}

// ---------------------------------------------------------------------------
// 第 25 格：斜边 + albedo 双变 —— "谁更准"由 albedo 对比决定
// ---------------------------------------------------------------------------

fn matb2_arm(band: f32, fb: &str, auto: bool) -> (f64, f64, f64, f64, f64) {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_fb, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;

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
    let env = |p: Vec3, n: Vec3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);

    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: Vec3| -> f32 { p.x * ca + p.z * sa };
    let rough_of = |sg: f32| -> f32 {
        if band <= 1e-6 {
            if sg < 0.0 { 0.10 } else { 0.40 }
        } else {
            let t = ((sg + band) / (2.0 * band)).clamp(0.0, 1.0);
            let sm = t * t * (3.0 - 2.0 * t);
            0.10 + 0.30 * sm
        }
    };

    let shade = |q: Vec3, nq: Vec3, prim: usize, rng: &mut Rng| -> Vec3 {
        let sg = sg_of(q);
        let alb = if prim == 0 && sg > 0.0 {
            Vec3::new(0.18, 0.18, 0.19)
        } else {
            s.prims[prim].albedo
        };
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        Vec3::new(
            alb.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            alb.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            alb.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| Vec3::new(0.0, 0.0, 0.0));
    let pc = Vec3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = room_box();
    let pn = Vec3::new(0.0, 1.0, 0.0);
    let mut sh1 = shade;
    let (cube, _p) = capture_gi(&s, pc, 48, &mut sh1);
    let mut shv = shade;
    let (pv, _ms, _sk) = planar_view_flip(&cam, &s, Vec3::new(0.0, 0.0, 0.0), pn, &mut shv, 2);

    let mut map = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        map[i] = rough_of(sg_of(gi.pos[i]));
    }

    let mut m = MixParams::default();
    m.rough = 0.10;
    m.cone = 8;
    m.feather_px = 1.0;
    m.truth_cone = 16;
    m.sky_if_up = true;
    m.auto_w = auto;
    m.planar_w = if fb == "平面" { 1.0 } else { 0.0 };
    if fb == "平面" {
        m.fb = depth_contract::hybrid::Fb::Planar;
    }
    let mut pan = MirrorPanels::new(BW, BH);
    let mut sh2 = shade;
    let st = measure_rough_mix_fb(
        &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh2, 0, pn, 0.9, 0.04,
        &SsrParams::default(), &m, Some(&pv), Some(&map), &mut pan,
    );

    let mut sp = Vec::new();
    let mut stp = Vec::new();
    for y in 0..BH {
        for x in 0..BW {
            let i = y * BW + x;
            if gi.prim[i] != 0 {
                continue;
            }
            for j in [i + 1, i + BW] {
                if j >= BW * BH || gi.prim[j] != 0 {
                    continue;
                }
                if (sg_of(gi.pos[i]) < 0.0) == (sg_of(gi.pos[j]) < 0.0) {
                    continue;
                }
                sp.push((luma(pan.par[i]) - luma(pan.par[j])).abs());
                stp.push((luma(pan.truth[i]) - luma(pan.truth[j])).abs());
            }
        }
    }
    let p95 = |v: &mut Vec<f32>| -> f64 {
        if v.is_empty() {
            return 0.0;
        }
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v[((v.len() as f32 * 0.95) as usize).min(v.len() - 1)] as f64
    };
    let (a, b) = (p95(&mut sp), p95(&mut stp));
    (st.err, st.pct, st.seam_p95 / st.truth_seam_p95.max(1e-9), a, b)
}

/// 契约 85：**albedo 一换，"谁更准"就翻面**：斜 30° 边界上，平面接管 11.9% / 能量 102.0%，
/// 探针 35.7% / 能量 131.4%。第 23–24 格"粗糙度决定分工"的结论在 albedo 对比大的场景下不成立。
#[test]
fn albedo_contrast_flips_which_fallback_is_accurate() {
    let (ep, pp, _rp, _sp, _tp) = matb2_arm(0.0, "平面", false);
    let (en, pn2, _rn, _sn, _tn) = matb2_arm(0.0, "探针", false);
    println!("[contract] 斜边界：平面 {ep:.1}% / 能量 {pp:.1}%；探针 {en:.1}% / 能量 {pn2:.1}%");
    assert!(ep < en * 0.6, "平面没有明显更准（{ep:.1}% vs {en:.1}%）");
    assert!(pp < pn2, "平面的能量没有更接近（{pp:.1}% vs {pn2:.1}%）");
    assert!(pn2 > 115.0, "探针的能量没有明显超出（{pn2:.1}%）");
}

/// 契约 86：**斜边上"硬切 auto_w 不新增缝"仍成立**：接缝 1.15× 与纯探针完全一致，
/// 边界阶跃 0.0259 也一致（真值 0.0132）—— 斜边只把"真边"变成斜的，没改变这条性质。
#[test]
fn auto_weight_still_hides_in_an_oblique_edge() {
    let (_ea, _pa, ra, spa, _ta) = matb2_arm(0.0, "混合", true);
    let (_en, _pn, rn, spn, _tn) = matb2_arm(0.0, "探针", false);
    println!("[contract] 斜硬切 auto_w {ra:.2}× / 阶跃 {spa:.4}；纯探针 {rn:.2}× / 阶跃 {spn:.4}");
    assert!((ra - rn).abs() < 0.15, "auto_w 在斜边上多出了缝（{ra:.2}× vs {rn:.2}×）");
    assert!((spa - spn).abs() < spn * 0.15, "auto_w 在斜边上改变了边界阶跃");
}

/// 契约 87：**世界空间过渡带在斜边上明确变差**：0.10 m → 1.32×、0.25 m → 1.34×，
/// 而硬切是 1.15×。第 24 格"过渡带不可靠"在这里升级成"方向是反的"。
#[test]
fn a_world_space_band_makes_the_oblique_seam_worse() {
    let (_e0, _p0, r0, _s0, _t0) = matb2_arm(0.0, "混合", true);
    let (_e1, _p1, r1, _s1, _t1) = matb2_arm(0.10, "混合", true);
    let (_e2, _p2, r2, _s2, _t2) = matb2_arm(0.25, "混合", true);
    println!("[contract] 斜接缝：硬切 {r0:.2}×；带.10 {r1:.2}×；带.25 {r2:.2}×");
    assert!(r1 > r0 && r2 > r0, "世界空间过渡带没有让斜接缝更差（{r1:.2}× / {r2:.2}× vs {r0:.2}×）");
}

// ---------------------------------------------------------------------------
// 第 26 格：albedo 对比扫描 —— 探针的错全在暗半，平面的错全在亮半
// ---------------------------------------------------------------------------

fn alb_arm(alb_dark: f32, mech: &str) -> (f64, f64, f64, f64, f64) {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_fb, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;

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
    let env = |p: Vec3, n: Vec3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);

    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: Vec3| -> f32 { p.x * ca + p.z * sa };

    let shade = |q: Vec3, nq: Vec3, prim: usize, rng: &mut Rng| -> Vec3 {
        let sg = sg_of(q);
        let alb = if prim == 0 && sg > 0.0 {
            Vec3::new(alb_dark, alb_dark, alb_dark + 0.01)
        } else {
            s.prims[prim].albedo
        };
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        Vec3::new(
            alb.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            alb.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            alb.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| Vec3::new(0.0, 0.0, 0.0));
    let pc = Vec3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = room_box();
    let pn = Vec3::new(0.0, 1.0, 0.0);
    let mut sh1 = shade;
    let (cube, _p) = capture_gi(&s, pc, 48, &mut sh1);
    let mut shv = shade;
    let (pv, _ms, _sk) = planar_view_flip(&cam, &s, Vec3::new(0.0, 0.0, 0.0), pn, &mut shv, 2);

    let map = vec![0.40f32; BW * BH];

    let mut m = MixParams::default();
    m.rough = 0.40;
    m.cone = 8;
    m.feather_px = 1.0;
    m.truth_cone = 16;
    m.sky_if_up = true;
    m.planar_w = if mech == "平面" { 1.0 } else { 0.0 };
    if mech == "平面" {
        m.fb = depth_contract::hybrid::Fb::Planar;
    }
    let mut pan = MirrorPanels::new(BW, BH);
    let mut sh2 = shade;
    let st = measure_rough_mix_fb(
        &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh2, 0, pn, 0.9, 0.04,
        &SsrParams::default(), &m, Some(&pv), Some(&map), &mut pan,
    );

    let (mut nl, mut dl, mut nd, mut dd, mut sp, mut st_sum) = (0.0f64, 1e-12f64, 0.0f64, 1e-12f64, 0.0f64, 1e-12f64);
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
            sp += a;
            st_sum += b;
        }
    }
    (
        st.err,
        nl / dl * 100.0,
        nd / dd * 100.0,
        sp / st_sum * 100.0,
        st.seam_p95 / st.truth_seam_p95.max(1e-9),
    )
}

/// 契约 88：**探针的误差全在暗半，且随对比度线性涨**：暗半 30.1%（albedo 0.52，无对比）
/// → 78.9%（0.05）；同一张图上左半（亮）恒定 20.3%。右半能量 97.0% → 177.4%，是"暗面被当亮面"。
#[test]
fn probe_error_lives_entirely_on_the_dark_half() {
    let (e1, l1, d1, p1, _r1) = alb_arm(0.52, "探针");
    let (e2, l2, d2, p2, _r2) = alb_arm(0.05, "探针");
    println!("[contract] 探针 alb .52：{e1:.1}% 亮半 {l1:.1}% 暗半 {d1:.1}% 暗半能量 {p1:.1}%");
    println!("[contract] 探针 alb .05：{e2:.1}% 亮半 {l2:.1}% 暗半 {d2:.1}% 暗半能量 {p2:.1}%");
    assert!((l1 - l2).abs() < 1.0, "亮半误差随暗半 albedo 变了（{l1:.1}% vs {l2:.1}%）");
    assert!(d2 > d1 * 2.0, "暗半误差没随对比度翻倍（{d1:.1}% → {d2:.1}%）");
    assert!(p2 > p1 + 60.0, "暗半能量没有明显超出（{p1:.1}% → {p2:.1}%）");
}

/// 契约 89：**平面的误差全在亮半（rough 0.4 的能量亏空），且不随 albedo 变**：
/// 亮半恒定 50.7%，暗半 35.2% → 31.0%。⇒ 两个估计器错在不同半边，"整体误差"是个混合量。
#[test]
fn planar_error_lives_on_the_light_half() {
    let (_e1, l1, d1, p1, _r1) = alb_arm(0.52, "平面");
    let (_e2, l2, d2, p2, _r2) = alb_arm(0.05, "平面");
    println!("[contract] 平面 alb .52：亮半 {l1:.1}% 暗半 {d1:.1}% 暗半能量 {p1:.1}%");
    println!("[contract] 平面 alb .05：亮半 {l2:.1}% 暗半 {d2:.1}% 暗半能量 {p2:.1}%");
    assert!((l1 - l2).abs() < 1.0, "亮半误差随 albedo 变了（{l1:.1}% vs {l2:.1}%）");
    assert!(l1 > d1, "亮半并不比暗半差（{l1:.1}% vs {d1:.1}%）");
    assert!(l1 > 40.0, "亮半误差没有明显偏大（{l1:.1}%）");
}

/// 契约 90：**整体交叉点在 albedo ≈ 0.22–0.30**：0.30 探针 28.8% < 平面 34.1%；0.22 平面 32.0% < 探针 33.1%；
/// 0.08 时差距拉到 7.9 个点（37.9% vs 45.8%）。
#[test]
fn overall_crossover_sits_at_albedo_022_to_030() {
    let (ep3, _lp3, _dp3, _pp3, _rp3) = alb_arm(0.30, "平面");
    let (en3, _ln3, _dn3, _pn3, _rn3) = alb_arm(0.30, "探针");
    let (ep2, _lp2, _dp2, _pp2, _rp2) = alb_arm(0.22, "平面");
    let (en2, _ln2, _dn2, _pn2, _rn2) = alb_arm(0.22, "探针");
    let (ep0, _lp0, _dp0, _pp0, _rp0) = alb_arm(0.08, "平面");
    let (en0, _ln0, _dn0, _pn0, _rn0) = alb_arm(0.08, "探针");
    println!("[contract] 0.30：探针 {en3:.1}% vs 平面 {ep3:.1}%");
    println!("[contract] 0.22：探针 {en2:.1}% vs 平面 {ep2:.1}%");
    println!("[contract] 0.08：探针 {en0:.1}% vs 平面 {ep0:.1}%");
    assert!(en3 < ep3, "0.30 上探针没有更准（{en3:.1}% vs {ep3:.1}%）");
    assert!(ep2 < en2, "0.22 上平面没有反超（{ep2:.1}% vs {en2:.1}%）");
    assert!(ep0 < en0 - 5.0, "0.08 上差距没有拉开（{ep0:.1}% vs {en0:.1}%）");
}

// ---------------------------------------------------------------------------
// 第 27 格：逐像素 albedo 权重接管
// ---------------------------------------------------------------------------

fn pw_arm(alb_dark: f32, mech: &str) -> (f64, f64, f64, f64) {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_alb, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;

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
    let env = |p: Vec3, n: Vec3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);

    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: Vec3| -> f32 { p.x * ca + p.z * sa };

    let shade = |q: Vec3, nq: Vec3, prim: usize, rng: &mut Rng| -> Vec3 {
        let sg = sg_of(q);
        let alb = if prim == 0 && sg > 0.0 {
            Vec3::new(alb_dark, alb_dark, alb_dark + 0.01)
        } else {
            s.prims[prim].albedo
        };
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        Vec3::new(
            alb.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            alb.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            alb.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| Vec3::new(0.0, 0.0, 0.0));
    let pc = Vec3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = room_box();
    let pn = Vec3::new(0.0, 1.0, 0.0);
    let mut sh1 = shade;
    let (cube, _p) = capture_gi(&s, pc, 48, &mut sh1);
    let mut shv = shade;
    let (pv, _ms, _sk) = planar_view_flip(&cam, &s, Vec3::new(0.0, 0.0, 0.0), pn, &mut shv, 2);

    let mut alb_map = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        alb_map[i] = if sg_of(gi.pos[i]) > 0.0 {
            alb_dark
        } else {
            luma(s.prims[0].albedo)
        };
    }
    let map = vec![0.40f32; BW * BH];

    let mut m = MixParams::default();
    m.rough = 0.40;
    m.cone = 8;
    m.feather_px = 1.0;
    m.truth_cone = 16;
    m.sky_if_up = true;
    match mech {
        "平面" => {
            m.fb = depth_contract::hybrid::Fb::Planar;
            m.planar_w = 1.0;
        }
        "逐像素" => m.alb_w = true,
        _ => {}
    }
    let mut pan = MirrorPanels::new(BW, BH);
    let mut sh2 = shade;
    let st = measure_rough_mix_alb(
        &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh2, 0, pn, 0.9, 0.04,
        &SsrParams::default(), &m, Some(&pv), Some(&map), Some(&alb_map), &mut pan,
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
    // 边界残差：albedo 边界两侧，|hyb 差| 比 |truth 差| 多出来多少（p95 比值）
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
    let q95 = |v: &[f64]| -> f64 {
        if v.is_empty() {
            return 0.0;
        }
        let mut c = v.to_vec();
        c.sort_by(|a, b| a.partial_cmp(b).unwrap());
        c[(((c.len() - 1) as f64) * 0.95).round() as usize]
    };
    (st.err, nd / dd * 100.0, nl / dl * 100.0, q95(&br) / q95(&tr).max(1e-9))
}

/// 契约 91：**权重不越界** —— albedo 全在 0.30 以上时（0.52），逐像素权重必须逐项退化成纯探针：
/// 总误差 27.2% / 暗半 30.9% / 亮半 20.7%，三项都与纯探针完全一致。
#[test]
fn albedo_weight_is_exactly_probe_when_nothing_is_dark() {
    let (ep, dp, lp, _bp) = pw_arm(0.52, "探针");
    let (ew, dw, lw, _bw) = pw_arm(0.52, "逐像素");
    println!("[contract] alb .52 探针 {ep:.1}% / 暗 {dp:.1}% / 亮 {lp:.1}%");
    println!("[contract] alb .52 逐像素 {ew:.1}% / 暗 {dw:.1}% / 亮 {lw:.1}%");
    assert!((ep - ew).abs() < 0.2, "总量变了（{ep:.1}% vs {ew:.1}%）");
    assert!((dp - dw).abs() < 0.2, "暗半变了（{dp:.1}% vs {dw:.1}%）");
    assert!((lp - lw).abs() < 0.2, "亮半变了（{lp:.1}% vs {lw:.1}%）");
}

/// 契约 92：**逐像素权重同时赢过两个纯估计器**：alb 0.22 时 19.8% < 探针 33.4% < 平面 32.2% 都在下方，
/// 且亮半保持探针的 20.7%、暗半接近平面的 17.7%（19.1%）。"两半各用各的"成立。
#[test]
fn per_pixel_weight_beats_both_pure_estimators() {
    let (ep, dp, lp, _bp) = pw_arm(0.22, "探针");
    let (ef, df, _lf, _bf) = pw_arm(0.22, "平面");
    let (ew, dw, lw, _bw) = pw_arm(0.22, "逐像素");
    println!("[contract] alb .22 探针 {ep:.1}% 暗 {dp:.1}% 亮 {lp:.1}%");
    println!("[contract] alb .22 平面 {ef:.1}% 暗 {df:.1}%");
    println!("[contract] alb .22 逐像素 {ew:.1}% 暗 {dw:.1}% 亮 {lw:.1}%");
    assert!(ew < ep * 0.75 && ew < ef * 0.75, "没有同时赢两方（{ew:.1}%）");
    assert!((lw - lp).abs() < 1.0, "亮半没退回探针（{lw:.1}% vs {lp:.1}%）");
    assert!(dw < dp * 0.6, "暗半没明显改善（{dw:.1}% vs {dp:.1}%）");
    assert!(dw < df * 1.25, "暗半比纯平面差太多（{dw:.1}% vs {df:.1}%）");
}

/// 契约 93：**权重不会在边界造新台阶**：alb 0.05 时边界残差 0.57× < 纯探针 0.92×，
/// 总误差 26.6% < 平面 41.8% < 探针 49.9%。
#[test]
fn per_pixel_weight_does_not_add_a_step_at_the_boundary() {
    let (ep, _dp, _lp, bp) = pw_arm(0.05, "探针");
    let (ef, _df, _lf, _bf) = pw_arm(0.05, "平面");
    let (ew, _dw, _lw, bw) = pw_arm(0.05, "逐像素");
    println!("[contract] alb .05 探针 {ep:.1}%（界残差 {bp:.2}×）");
    println!("[contract] alb .05 平面 {ef:.1}%");
    println!("[contract] alb .05 逐像素 {ew:.1}%（界残差 {bw:.2}×）");
    assert!(ew < ef * 0.8, "没赢过平面（{ew:.1}% vs {ef:.1}%）");
    assert!(ew < ep * 0.65, "没明显赢过探针（{ew:.1}% vs {ep:.1}%）");
    assert!(bw < bp - 0.2, "边界残差反而变大了（{bw:.2}× vs {bp:.2}×）");
}

// ---------------------------------------------------------------------------
// 第 28 格：albedo × rough 联合权重
// ---------------------------------------------------------------------------

fn jw_arm(alb_dark: f32, rough: f32, mech: &str) -> (f64, f64, f64) {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_alb, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;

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
    let env = |p: Vec3, n: Vec3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);

    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: Vec3| -> f32 { p.x * ca + p.z * sa };

    let shade = |q: Vec3, nq: Vec3, prim: usize, rng: &mut Rng| -> Vec3 {
        let sg = sg_of(q);
        let alb = if prim == 0 && sg > 0.0 {
            Vec3::new(alb_dark, alb_dark, alb_dark + 0.01)
        } else {
            s.prims[prim].albedo
        };
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        Vec3::new(
            alb.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            alb.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            alb.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| Vec3::new(0.0, 0.0, 0.0));
    let pc = Vec3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = room_box();
    let pn = Vec3::new(0.0, 1.0, 0.0);
    let mut sh1 = shade;
    let (cube, _p) = capture_gi(&s, pc, 48, &mut sh1);
    let mut shv = shade;
    let (pv, _ms, _sk) = planar_view_flip(&cam, &s, Vec3::new(0.0, 0.0, 0.0), pn, &mut shv, 2);

    let mut alb_map = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        alb_map[i] = if sg_of(gi.pos[i]) > 0.0 {
            alb_dark
        } else {
            luma(s.prims[0].albedo)
        };
    }
    let map = vec![rough; BW * BH];

    let mut m = MixParams::default();
    m.rough = rough;
    m.cone = 8;
    m.feather_px = 1.0;
    m.truth_cone = 16;
    m.sky_if_up = true;
    match mech {
        "平面" => {
            m.fb = depth_contract::hybrid::Fb::Planar;
            m.planar_w = 1.0;
        }
        "alb权重" => m.alb_w = true,
        "联合" => m.joint_w = true,
        _ => {}
    }
    let mut pan = MirrorPanels::new(BW, BH);
    let mut sh2 = shade;
    let st = measure_rough_mix_alb(
        &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh2, 0, pn, 0.9, 0.04,
        &SsrParams::default(), &m, Some(&pv), Some(&map), Some(&alb_map), &mut pan,
    );

    let (mut nd, mut dd) = (0.0f64, 1e-12f64);
    for i in 0..BW * BH {
        if gi.prim[i] != 0 || sg_of(gi.pos[i]) < 0.0 {
            continue;
        }
        nd += (luma(pan.par[i]) as f64 - luma(pan.truth[i]) as f64).abs();
        dd += luma(pan.truth[i]) as f64;
    }
    // 边界残差 p95 比值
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
    let q95 = |v: &[f64]| -> f64 {
        if v.is_empty() {
            return 0.0;
        }
        let mut c = v.to_vec();
        c.sort_by(|a, b| a.partial_cmp(b).unwrap());
        c[(((c.len() - 1) as f64) * 0.95).round() as usize]
    };
    (st.err, nd / dd * 100.0, q95(&br) / q95(&tr).max(1e-9))
}

/// 契约 94：**rough 项在 0.40 处是 0，联合权重必须与 alb 权重逐项相同**（19.8% / 19.1% / 0.56×）。
#[test]
fn joint_weight_is_inert_at_high_roughness() {
    let (_e1, _d1, b1) = jw_arm(0.22, 0.40, "alb权重");
    let (e2, d2, b2) = jw_arm(0.22, 0.40, "联合");
    println!("[contract] r0.40 alb权重 {e2:.1}% 暗 {d2:.1}% 界 {b1:.2}×");
    assert!((e2 - 19.8).abs() < 0.6, "联合 r.40 总误差偏了（{e2:.1}%）");
    assert!((d2 - 19.1).abs() < 0.6, "联合 r.40 暗半偏了（{d2:.1}%）");
    assert!((b2 - b1).abs() < 0.02, "界残差与纯 alb 权重不一致（{b2:.2}× vs {b1:.2}×）");
}

/// 契约 95：**rough 项真正的收益在边界、不在总量**：rough 0.10 时探针界残差 1.61×，
/// 平面/联合 1.02×，总误差 7.3% → 7.0%（只换回 0.3 个点）。
#[test]
fn rough_weight_buys_boundary_not_total_error() {
    let (ep, dp, bp) = jw_arm(0.52, 0.10, "探针");
    let (ej, dj, bj) = jw_arm(0.52, 0.10, "联合");
    println!("[contract] r0.10 探针 {ep:.1}% 暗 {dp:.1}% 界 {bp:.2}×");
    println!("[contract] r0.10 联合 {ej:.1}% 暗 {dj:.1}% 界 {bj:.2}×");
    assert!(ej <= ep, "联合比探针还差（{ej:.1}% vs {ep:.1}%）");
    assert!(bp - bj > 0.4, "界残差没降下去（{bp:.2}× vs {bj:.2}×）");
}

/// 契约 96：**rough 0.10 时所有机制都撞到 7% 附近的地板**（探针 7.3 / 平面 7.0 / 联合 7.0）：
/// 低粗糙区误差瓶颈已不在"选哪个兜底"，换估计器最多换回 0.3 个点。
#[test]
fn low_roughness_hits_an_error_floor_near_seven_percent() {
    let (ep, _dp, _bp) = jw_arm(0.52, 0.10, "探针");
    let (ef, _df, _bff) = jw_arm(0.52, 0.10, "平面");
    let (ej, _dj, _bj) = jw_arm(0.52, 0.10, "联合");
    println!("[contract] r0.10 三机制 {ep:.1}% / {ef:.1}% / {ej:.1}%");
    assert!(ep < 8.0 && ef < 8.0 && ej < 8.0, "地板不在 8% 以内");
    assert!((ep - ef).abs() < 1.0, "两者差得比预期大（{ep:.1}% vs {ef:.1}%）");
}

// ---------------------------------------------------------------------------
// 第 29 格：7% 地板的归因
// ---------------------------------------------------------------------------

fn er_arm(sunspp: usize, cone: usize, steps: usize) -> (f64, f64, f64, usize, usize) {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_alb, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const ALB: f32 = 0.52;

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
    let env = |p: Vec3, n: Vec3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);

    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: Vec3| -> f32 { p.x * ca + p.z * sa };

    let shade = |q: Vec3, nq: Vec3, prim: usize, rng: &mut Rng| -> Vec3 {
        let sg = sg_of(q);
        let alb = if prim == 0 && sg > 0.0 {
            Vec3::new(ALB, ALB, ALB + 0.01)
        } else {
            s.prims[prim].albedo
        };
        let e = s.sun_irradiance(q, nq, sunspp, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        Vec3::new(
            alb.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            alb.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            alb.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| Vec3::new(0.0, 0.0, 0.0));
    let pc = Vec3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = room_box();
    let pn = Vec3::new(0.0, 1.0, 0.0);
    let mut sh1 = shade;
    let (cube, _p) = capture_gi(&s, pc, 48, &mut sh1);
    let mut shv = shade;
    let (pv, _ms, _sk) = planar_view_flip(&cam, &s, Vec3::new(0.0, 0.0, 0.0), pn, &mut shv, 2);

    let mut alb_map = vec![ALB; BW * BH];
    for i in 0..BW * BH {
        if sg_of(gi.pos[i]) <= 0.0 {
            alb_map[i] = luma(s.prims[0].albedo);
        }
    }
    let map = vec![0.10f32; BW * BH];

    let mut prm = SsrParams::default();
    prm.steps = steps;

    let mut m = MixParams::default();
    m.rough = 0.10;
    m.cone = cone;
    m.feather_px = 1.0;
    m.truth_cone = 16;
    m.sky_if_up = true;
    m.joint_w = true;

    let mut pan = MirrorPanels::new(BW, BH);
    let mut sh2 = shade;
    let st = measure_rough_mix_alb(
        &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh2, 0, pn, 0.9, 0.04,
        &prm, &m, Some(&pv), Some(&map), Some(&alb_map), &mut pan,
    );
    (st.err, st.err_hit, st.err_fb, st.n_hit, st.n_fb)
}

/// 契约 97：**五个采样类旋钮全都不是地板**：太阳 spp 16 / 近似锥 32 各自与基线的差都 < 0.2 个点。
#[test]
fn sampling_knobs_do_not_move_the_floor() {
    let (e0, _h0, _f0, _n0, _m0) = er_arm(1, 8, 64);
    let (e1, _h1, _f1, _n1, _m1) = er_arm(16, 8, 64);
    let (e2, _h2, _f2, _n2, _m2) = er_arm(1, 32, 64);
    println!("[contract] 基线 {e0:.2}% / 太阳16 {e1:.2}% / 锥32 {e2:.2}%");
    assert!((e0 - 6.98).abs() < 0.5, "基线漂了（{e0:.2}%）");
    assert!((e1 - e0).abs() < 0.2, "太阳采样有影响（{e1:.2}% vs {e0:.2}%）");
    assert!((e2 - e0).abs() < 0.2, "锥数有影响（{e2:.2}% vs {e0:.2}%）");
}

/// 契约 98：**关掉 SSR 误差翻近三倍**（6.98% → 19.77%），且此时所有像素都归入兜底桶（n_hit = 0）。
#[test]
fn ssr_is_load_bearing_not_optional() {
    let (e0, _h0, _f0, n0, _m0) = er_arm(1, 8, 64);
    let (e3, _h3, _f3, n3, nf3) = er_arm(1, 8, 0);
    println!("[contract] 有 SSR {e0:.2}%（命中 {n0} px）/ 无 SSR {e3:.2}%（兜底 {nf3} px）");
    assert!(e3 > e0 * 2.5, "关 SSR 没有明显变差（{e3:.2}% vs {e0:.2}%）");
    assert_eq!(n3, 0, "无 SSR 时不该还有命中桶像素");
}

/// 契约 99：**地板在命中半边**：命中桶 3148 px 误差 14.97%，兜底桶 3476 px 误差 1.35%（11×），
/// 命中桶占 47%。⇒ 7% 是"47% 的像素错 15%"与"52% 的像素错 1.4%"的加权混合，不是均匀分布。
#[test]
fn the_floor_lives_on_the_hit_half() {
    let (e0, eh, ef, nh, nf) = er_arm(1, 8, 64);
    let share = nh as f64 / (nh + nf) as f64;
    println!("[contract] 总 {e0:.2}%｜命中 {nh} px {eh:.2}%｜兜底 {nf} px {ef:.2}%｜命中占 {:.0}%", share * 100.0);
    assert!(eh > ef * 8.0, "命中桶没有明显更差（{eh:.2}% vs {ef:.2}%）");
    assert!(ef < 3.0, "兜底桶不再接近真值（{ef:.2}%）");
    assert!(share > 0.40 && share < 0.55, "命中占比超出预期（{:.0}%）", share * 100.0);
}

// ---------------------------------------------------------------------------
// 第 30 格：命中桶 15% 的机制
// ---------------------------------------------------------------------------

fn h15_arm(alb_dark: f32) -> (f64, f64, f64, f64, usize, usize) {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::rough::ggx_reflect;
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::{trace_ssr_dir, SsrParams};

    const BW: usize = 160;
    const BH: usize = 120;
    const K: usize = 8;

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
    let env_at = |p: Vec3, n: Vec3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env_at);

    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: Vec3| -> f32 { p.x * ca + p.z * sa };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| Vec3::new(0.0, 0.0, 0.0));
    let prm = SsrParams::default();
    let pn = Vec3::new(0.0, 1.0, 0.0);
    let alpha_g = (0.10f32 * 0.10).max(1e-4);

    let shade = |q: Vec3, nq: Vec3, prim: usize, rng: &mut Rng| -> Vec3 {
        let a = if prim == 0 && sg_of(q) > 0.0 {
            Vec3::new(alb_dark, alb_dark, alb_dark + 0.01)
        } else {
            s.prims[prim].albedo
        };
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env_at(q, nq);
        let ei = s.gather(q, nq);
        Vec3::new(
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

    let mut rng = Rng(0x3a17);
    for i in 0..BW * BH {
        if gi.prim[i] != 0 || gi.normal[i].dot(pn) < 0.9 {
            continue;
        }
        let p = gi.pos[i];
        let nn = gi.normal[i];
        let v = (p - cam.eye).normalize();
        let o = p + nn * 1e-4;
        let sg_px = sg_of(p) > 0.0;
        let mut ssr_acc = Vec3::new(0.0, 0.0, 0.0);
        let mut ana_acc = Vec3::new(0.0, 0.0, 0.0);
        let mut dir_acc = Vec3::new(0.0, 0.0, 0.0);
        let mut ana_first: Option<Vec3> = None;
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
                let a_dir = if h.prim == 0 && sg_of(h.p) > 0.0 {
                    Vec3::new(alb_dark, alb_dark, alb_dark + 0.01)
                } else {
                    s.prims[h.prim].albedo
                };
                let e0 = s.sun_irradiance(h.p, h.n, 1, &mut rng);
                dir_acc = dir_acc + Vec3::new(
                    a_dir.x / std::f32::consts::PI * e0.x,
                    a_dir.y / std::f32::consts::PI * e0.y,
                    a_dir.z / std::f32::consts::PI * e0.z,
                );
            }
            if let Ok(h) = trace_ssr_dir(&cam, &gi, p, nn, r, &prm) {
                ssr_acc = ssr_acc + h.color;
                n_ssr += 1;
            }
        }
        if n_ssr == 0 || n_ana == 0 {
            continue;
        }
        let sm = ssr_acc * (1.0 / n_ssr as f32);
        let am = ana_acc * (1.0 / n_ana as f32);
        let dm = dir_acc * (1.0 / n_ana as f32);
        e_same[i] = (luma(sm) as f64 - luma(am) as f64).abs();
        e_dir[i] = (luma(sm) as f64 - luma(dm) as f64).abs();
        e_cone[i] = (luma(am) as f64 - luma(ana_first.unwrap()) as f64).abs();
        truth[i] = luma(am) as f64;
    }

    let (mut s1, mut t1, mut n1) = (0.0f64, 1e-12f64, 0usize);
    let (mut s2, mut t2, mut n2) = (0.0f64, 1e-12f64, 0usize);
    let (mut c2, mut d2) = (0.0f64, 0.0f64);
    for i in 0..BW * BH {
        if truth[i] <= 0.0 {
            continue;
        }
        if cross[i] > 0 {
            s1 += e_same[i];
            t1 += truth[i];
            n1 += 1;
        } else {
            s2 += e_same[i];
            t2 += truth[i];
            n2 += 1;
            c2 += e_cone[i];
            d2 += e_dir[i];
        }
    }
    (
        s1 / t1 * 100.0,
        s2 / t2 * 100.0,
        c2 / n2.max(1) as f64 / (t2 / n2.max(1) as f64) * 100.0,
        d2 / t2 * 100.0,
        n1,
        n2,
    )
}

/// 契约 100：**15% 是"同一方向下 SSR 取到的颜色 vs 解析取到的颜色"**（未跨边组 14.56%），
/// 而锥平均只贡献 5.11% —— 不是锥采样，也不是跨 albedo 边。
#[test]
fn hit_error_is_a_same_direction_colour_gap() {
    let (_sc, scl, cone, _d, _n1, n2) = h15_arm(0.52);
    println!("[contract] 未跨边 {n2} px：同方向差 {scl:.2}% ｜ 锥均值 {cone:.2}%");
    assert!(scl > 12.0 && scl < 18.0, "同方向差不在 15% 量级（{scl:.2}%）");
    assert!(cone < 8.0, "锥均值不该这么大（{cone:.2}%）");
    assert!(scl > cone * 2.0, "同方向差没有明显大于锥均值");
}

/// 契约 101：**跨 albedo 边不是主因**：跨边组只占 ~9%（297/3176），同方向差 16.3% vs 未跨边 14.6%，
/// 只高 1.8 个点。
#[test]
fn albedo_edge_crossing_is_a_minority_of_the_error() {
    let (scr, scl, _c, _d, n1, n2) = h15_arm(0.52);
    let share = n1 as f64 / (n1 + n2) as f64;
    println!("[contract] 跨边 {n1} px（{:.1}%）{scr:.2}% ｜ 未跨边 {n2} px {scl:.2}%", share * 100.0);
    assert!(share < 0.15, "跨边占比比预期大（{:.1}%）", share * 100.0);
    assert!(scr < scl + 4.0, "跨边比未跨边差太多（{scr:.2}% vs {scl:.2}%）");
}

/// 契约 102：**SSR 不是"只直射"**：vs 只直射 48.7%，vs 完整着色 14.6% —— 屏上缓冲里有环境/间接，
/// 差的不是通道，是几何/取色。
#[test]
fn ssr_carries_ambient_so_the_gap_is_geometric() {
    let (_scr, scl, _c, dir, _n1, _n2) = h15_arm(0.52);
    println!("[contract] vs 完整着色 {scl:.2}% ｜ vs 只直射 {dir:.2}%");
    assert!(dir > scl * 2.0, "只直射对照没有拉开（{dir:.2}% vs {scl:.2}%）");
    assert!(dir > 30.0, "只直射对照偏小（{dir:.2}%）");
}

// ---------------------------------------------------------------------------
// 第 31 格：分辨率假设
// ---------------------------------------------------------------------------

fn r31_arm(bw: usize, bh: usize) -> (f64, f64, f64, f64) {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::rough::ggx_reflect;
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::{trace_ssr_dir, SsrParams};

    const K: usize = 8;
    const ALB: f32 = 0.05;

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
    let env_at = |p: Vec3, n: Vec3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env_at);
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: Vec3| -> f32 { p.x * ca + p.z * sa };
    let shade = |q: Vec3, nq: Vec3, prim: usize, rng: &mut Rng| -> Vec3 {
        let a = if prim == 0 && sg_of(q) > 0.0 {
            Vec3::new(ALB, ALB, ALB + 0.01)
        } else {
            s.prims[prim].albedo
        };
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env_at(q, nq);
        let ei = s.gather(q, nq);
        Vec3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };
    let cam = base_camera(bw, bh);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| Vec3::new(0.0, 0.0, 0.0));
    let prm = SsrParams::default();
    let pn = Vec3::new(0.0, 1.0, 0.0);
    let alpha_g = (0.10f32 * 0.10).max(1e-4);

    let mut e_same = vec![0.0f64; bw * bh];
    let mut e_cone = vec![0.0f64; bw * bh];
    let mut truth = vec![0.0f64; bw * bh];
    let mut crossn = 0usize;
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
        let mut ssr_acc = Vec3::new(0.0, 0.0, 0.0);
        let mut ana_acc = Vec3::new(0.0, 0.0, 0.0);
        let mut ana_first: Option<Vec3> = None;
        let (mut n_ssr, mut n_ana, mut cross) = (0usize, 0usize, 0usize);
        for _ in 0..K {
            let r = ggx_reflect(&mut rng, nn, v, alpha_g)
                .unwrap_or_else(|| (v - nn * (2.0 * v.dot(nn))).normalize());
            if let Some(h) = s.trace(o, r) {
                let c = shade(h.p, h.n, h.prim, &mut rng);
                ana_acc = ana_acc + c;
                n_ana += 1;
                if (sg_of(h.p) > 0.0) != sg_px {
                    cross += 1;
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
        if cross > 0 {
            crossn += 1;
        }
        let sm = ssr_acc * (1.0 / n_ssr as f32);
        let am = ana_acc * (1.0 / n_ana as f32);
        e_same[i] = (luma(sm) as f64 - luma(am) as f64).abs();
        e_cone[i] = (luma(am) as f64 - luma(ana_first.unwrap()) as f64).abs();
        truth[i] = luma(am) as f64;
    }

    let (mut sa, mut ta, mut ca) = (0.0f64, 1e-12f64, 0.0f64);
    for i in 0..bw * bh {
        if truth[i] <= 0.0 {
            continue;
        }
        sa += e_same[i];
        ta += truth[i];
        ca += e_cone[i];
    }
    (
        sa / ta * 100.0,
        ca / hitn.max(1) as f64 / (ta / hitn.max(1) as f64) * 100.0,
        crossn as f64 / hitn.max(1) as f64 * 100.0,
        missn as f64 / (hitn + missn).max(1) as f64 * 100.0,
    )
}

/// 契约 103：**像素级取色假设被推翻**：160×120 → 320×240（4× 像素密度）同方向差只从 14.65% 到 14.23%，
/// 远不足以解释 15%。
#[test]
fn resolution_does_not_explain_the_hit_error() {
    let (s1, _c1, _x1, _m1) = r31_arm(160, 120);
    let (s2, _c2, _x2, _m2) = r31_arm(320, 240);
    println!("[contract] 160x120 {s1:.2}% → 320x240 {s2:.2}%");
    assert!(s1 > 12.0 && s1 < 17.0, "16 0 档不在 15% 量级（{s1:.2}%）");
    assert!((s1 - s2).abs() < 1.0, "分辨率把误差拉动了 1 点以上（{s1:.2}% → {s2:.2}%）");
}

/// 契约 104：**锥项与跨边占比不随分辨率变**（5.2% / 9.4% 两档一致）——动的是同一批几何关系。
#[test]
fn cone_and_edge_share_are_resolution_invariant() {
    let (_s1, c1, x1, _m1) = r31_arm(160, 120);
    let (_s2, c2, x2, _m2) = r31_arm(320, 240);
    println!("[contract] 锥均值 {c1:.2}%/{c2:.2}%，跨边 {x1:.1}%/{x2:.1}%");
    assert!((c1 - c2).abs() < 0.6, "锥项随分辨率变了");
    assert!((x1 - x2).abs() < 1.5, "跨边占比随分辨率变了");
}

/// 契约 105：**SSR 零命中率三档全同（~52%）**：屏幕覆盖结构不随分辨率变。
#[test]
fn screen_coverage_is_resolution_invariant() {
    let (_s1, _c1, _x1, m1) = r31_arm(160, 120);
    let (_s2, _c2, _x2, m2) = r31_arm(320, 240);
    println!("[contract] 零命中率 {m1:.1}% / {m2:.1}%");
    assert!((m1 - m2).abs() < 1.0, "零命中率随分辨率变了（{m1:.1}% vs {m2:.1}%）");
    assert!(m1 > 45.0 && m1 < 60.0, "零命中率不在 52% 附近（{m1:.1}%）");
}

// ---------------------------------------------------------------------------
// 第 32 格：命中点位置偏差 + 环境项对照
// ---------------------------------------------------------------------------

fn hp_arm() -> (f64, f64, f64, f64, f64, f64) {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::rough::ggx_reflect;
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::{trace_ssr_dir, SsrParams};

    const BW: usize = 160;
    const BH: usize = 120;
    const K: usize = 8;
    const ALB: f32 = 0.05;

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
    let env_at = |p: Vec3, n: Vec3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env_at);
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: Vec3| -> f32 { p.x * ca + p.z * sa };

    let shade2 = |q: Vec3, nq: Vec3, prim: usize, rng: &mut Rng| -> (Vec3, Vec3) {
        let a = if prim == 0 && sg_of(q) > 0.0 {
            Vec3::new(ALB, ALB, ALB + 0.01)
        } else {
            s.prims[prim].albedo
        };
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env_at(q, nq);
        let ei = s.gather(q, nq);
        (
            Vec3::new(
                a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
                a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
                a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
            ),
            Vec3::new(
                a.x / std::f32::consts::PI * (e.x + ei.x),
                a.y / std::f32::consts::PI * (e.y + ei.y),
                a.z / std::f32::consts::PI * (e.z + ei.z),
            ),
        )
    };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| Vec3::new(0.0, 0.0, 0.0));
    let prm = SsrParams::default();
    let pn = Vec3::new(0.0, 1.0, 0.0);
    let alpha_g = (0.10f32 * 0.10).max(1e-4);

    let mut d = Vec::new();
    let mut rel = Vec::new();
    let mut rel_ne = Vec::new();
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
            let (hp, ac, ne) = match s.trace(o, r) {
                Some(h) => {
                    let (f, n0) = shade2(h.p, h.n, h.prim, &mut rng);
                    (h.p, f, n0)
                }
                None => continue,
            };
            if let Ok(sh) = trace_ssr_dir(&cam, &gi, p, nn, r, &prm) {
                let sp = p + r * sh.t;
                d.push((sp - hp).length() as f64);
                let al = luma(ac) as f64;
                rel.push((luma(sh.color) as f64 - al).abs() / al.max(1e-6));
                let nl = luma(ne) as f64;
                rel_ne.push((luma(sh.color) as f64 - nl).abs() / nl.max(1e-6));
            }
        }
    }
    let q = |v: &[f64], p: f64| -> f64 {
        let mut c = v.to_vec();
        c.sort_by(|a, b| a.partial_cmp(b).unwrap());
        c[(((c.len() - 1) as f64) * p).round() as usize]
    };
    let n = d.len() as f64;
    let (md, mr) = (d.iter().sum::<f64>() / n, rel.iter().sum::<f64>() / n);
    let cov: f64 = d.iter().zip(rel.iter()).map(|(a, b)| (a - md) * (b - mr)).sum();
    let sd: f64 = d.iter().map(|a| (a - md).powi(2)).sum::<f64>().sqrt();
    let sr_: f64 = rel.iter().map(|b| (b - mr).powi(2)).sum::<f64>().sqrt();
    let corr = if sd > 0.0 && sr_ > 0.0 { cov / (sd * sr_) } else { 0.0 };
    (
        q(&d, 0.50),
        q(&d, 0.95),
        corr,
        mr * 100.0,
        rel_ne.iter().sum::<f64>() / n * 100.0,
        q(&rel_ne, 0.50) * 100.0,
    )
}

/// 契约 106：**命中点几乎不偏**：p50 ≤ 0.02 m、p95 ≤ 0.05 m，且距离与颜色差相关 < 0.15。
#[test]
fn hit_positions_are_accurate_and_uncorrelated_with_error() {
    let (p50, p95, corr, _rf, _rne, _p50ne) = hp_arm();
    println!("[contract] 命中点距离 p50 {p50:.3} m / p95 {p95:.3} m，相关 {corr:.3}");
    assert!(p50 < 0.02, "命中点中位偏移过大（{p50:.3} m）");
    assert!(p95 < 0.05, "命中点 p95 偏移过大（{p95:.3} m）");
    assert!(corr.abs() < 0.15, "距离与误差相关性过强（{corr:.3}）");
}

/// 契约 107：**15% 里约一半是"缓冲缺环境项"**：参照换成"太阳+间接（去环境）"后均值从 15.2% → 6.7%。
#[test]
fn half_of_the_hit_gap_is_a_missing_ambient_term() {
    let (_p50, _p95, _c, rf, rne, _p) = hp_arm();
    println!("[contract] vs 完整 {rf:.1}% → vs 去环境 {rne:.1}%");
    assert!(rf > 12.0, "完整参照差偏小（{rf:.1}%）");
    assert!(rne < rf * 0.65, "去环境参照没有明显收窄（{rne:.1}% vs {rf:.1}%）");
}

// ---------------------------------------------------------------------------
// 第 33 格：命中重着色
// ---------------------------------------------------------------------------

/// 逐像素三臂：(A 原始取色, B 补环境, C 完整重着色) 的同方向差
fn rsh_arm() -> (f64, f64, f64) {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::rough::ggx_reflect;
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::{trace_ssr_dir, SsrParams};

    const BW: usize = 160;
    const BH: usize = 120;
    const K: usize = 8;
    const ALB: f32 = 0.05;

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
    let env_at = |p: Vec3, n: Vec3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env_at);
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: Vec3| -> f32 { p.x * ca + p.z * sa };
    let shade = |q: Vec3, nq: Vec3, prim: usize, rng: &mut Rng| -> Vec3 {
        let a = if prim == 0 && sg_of(q) > 0.0 {
            Vec3::new(ALB, ALB, ALB + 0.01)
        } else {
            s.prims[prim].albedo
        };
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env_at(q, nq);
        let ei = s.gather(q, nq);
        Vec3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };
    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| Vec3::new(0.0, 0.0, 0.0));
    let prm = SsrParams::default();
    let pn = Vec3::new(0.0, 1.0, 0.0);
    let alpha_g = (0.10f32 * 0.10).max(1e-4);
    let (mut aa, mut ab, mut ac, mut tt) = (0.0f64, 0.0f64, 0.0f64, 1e-12f64);
    let mut rng = Rng(0x3a17);
    for i in 0..BW * BH {
        if gi.prim[i] != 0 || gi.normal[i].dot(pn) < 0.9 {
            continue;
        }
        let p = gi.pos[i];
        let nn = gi.normal[i];
        let v = (p - cam.eye).normalize();
        let o = p + nn * 1e-4;
        let (mut sa_, mut sb_, mut sc_, mut st_) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        let mut hit = false;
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
            let sp = p + r * h.t;
            let hn = gi.normal[h.idx];
            let a = if hp == 0 && sg_of(sp) > 0.0 {
                Vec3::new(ALB, ALB, ALB + 0.01)
            } else {
                s.prims[hp].albedo
            };
            let e = env_at(sp, hn);
            let b = h.color
                + Vec3::new(
                    a.x / std::f32::consts::PI * e.x,
                    a.y / std::f32::consts::PI * e.y,
                    a.z / std::f32::consts::PI * e.z,
                );
            let c = shade(sp, hn, hp, &mut rng);
            sa_ += luma(h.color) as f64;
            sb_ += luma(b) as f64;
            sc_ += luma(c) as f64;
            st_ += luma(truth) as f64;
            hit = true;
        }
        if !hit {
            continue;
        }
        aa += (sa_ - st_).abs();
        ab += (sb_ - st_).abs();
        ac += (sc_ - st_).abs();
        tt += st_;
    }
    (aa / tt * 100.0, ab / tt * 100.0, ac / tt * 100.0)
}

/// 混合器两臂：(总误差 A, 总误差 B, 命中桶 A, 命中桶 B)
fn rhyb_arm(rough: f32) -> (f64, f64, f64, f64) {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_alb_env, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const TK: usize = 16;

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
    let env = |p: Vec3, n: Vec3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: Vec3| -> f32 { p.x * ca + p.z * sa };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1, 1, &|_, _| Vec3::new(0.0, 0.0, 0.0));
    let pc = Vec3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (Vec3::new(-6.98, 0.0, -6.98), Vec3::new(4.40, 3.20, 6.98));
    let pn = Vec3::new(0.0, 1.0, 0.0);
    let prm = SsrParams::default();
    let mut shade = |q: Vec3, nq: Vec3, prim: usize, rng: &mut Rng| -> Vec3 {
        let a = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        Vec3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };
    let (cube, _pst) = capture_gi(&s, pc, 64, &mut shade);
    let (pv, _pms, _sk) = planar_view_flip(&cam, &s, Vec3::new(0.0, 0.0, 0.0), pn, &mut shade, 2);

    let mut alb_map = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        alb_map[i] = if sg_of(gi.pos[i]) > 0.0 { 0.05 } else { luma(s.prims[0].albedo) };
    }
    let map = vec![rough; BW * BH];
    let mut arms = Vec::new();
    for reshade in [false, true] {
        let mut m = MixParams::default();
        m.rough = rough;
        m.cone = 8;
        m.feather_px = 1.0;
        m.truth_cone = TK;
        m.sky_if_up = true;
        m.joint_w = true;
        m.reshade = reshade;
        let mut pan = MirrorPanels::new(BW, BH);
        let mut sh = shade;
        let st = measure_rough_mix_alb_env(
            &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m,
            Some(&pv), Some(&map), Some(&alb_map), &mut pan, &env,
        );
        arms.push((st.err, st.err_hit));
    }
    (arms[0].0, arms[1].0, arms[0].1, arms[1].1)
}

/// 契约 108：**逐像素：补环境项把 14.72% 砍到 3.67%（−75%）**，完整重着色只再值 0.5 点。
#[test]
fn reshade_cuts_the_same_direction_error_by_three_quarters() {
    let (ea, eb, ec) = rsh_arm();
    println!("[contract] A {ea:.2}% → B {eb:.2}% → C {ec:.2}%");
    assert!(eb < ea * 0.35, "补环境后仍有 {eb:.2}%（原 {ea:.2}%）");
    assert!(ec < 5.0, "完整重着色上限没到 5% 以下（{ec:.2}%）");
    assert!((eb - ec).abs() < 1.0, "只补环境与完整重着色差得太多（{eb:.2}% vs {ec:.2}%）");
}

/// 契约 109：**接进混合器：总量 6.95% → 2.32%，命中桶 14.94% → 3.67%**。
#[test]
fn reshade_cuts_hybrid_total_to_a_third() {
    let (ta, tb, ha, hb) = rhyb_arm(0.10);
    println!("[contract] 总量 {ta:.2}% → {tb:.2}%；命中桶 {ha:.2}% → {hb:.2}%");
    assert!(tb < ta * 0.45, "混合器总量没降到一半以下（{ta:.2}% → {tb:.2}%）");
    assert!(hb < 5.0, "命中桶没到 5% 以下（{hb:.2}%）");
    assert!(tb < 3.0, "总量没到 3% 以下（{tb:.2}%）");
}

/// 契约 110：**高粗糙也有效，但它只覆盖 275 px**：rough .40 命中桶 27.9% → 19.2%，
/// 总量只 27.5% → 25.2%（兜底桶 25.5% 才是那一档的瓶颈）。
#[test]
fn reshade_helps_rough_040_but_the_bottleneck_is_elsewhere() {
    let (ta, tb, ha, hb) = rhyb_arm(0.40);
    println!("[contract] r0.40 总量 {ta:.2}% → {tb:.2}%；命中桶 {ha:.2}% → {hb:.2}%");
    assert!(hb < ha * 0.80, "高粗糙命中桶没降 20% 以上（{ha:.2}% → {hb:.2}%）");
    assert!(tb < ta, "高粗糙总量反而变差（{ta:.2}% → {tb:.2}%）");
    assert!((ta - tb) < 4.0, "高粗糙总量不该大幅变化（{ta:.2}% → {tb:.2}%）");
}

// ---------------------------------------------------------------------------
// 第 34 格：命中桶 3.7% 的来源
// ---------------------------------------------------------------------------

/// 返回 (基准, 法线8bit, 缓冲8spp, 真值去间接) 四个同方向差
fn q34_probe() -> (f64, f64, f64, f64) {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::rough::ggx_reflect;
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::{trace_ssr_dir, SsrParams};

    const BW: usize = 160;
    const BH: usize = 120;
    const K: usize = 8;
    const ALB: f32 = 0.05;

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
    let env_at = |p: Vec3, n: Vec3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env_at);
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: Vec3| -> f32 { p.x * ca + p.z * sa };

    let cam = base_camera(BW, BH);
    let prm = SsrParams::default();
    let pn = Vec3::new(0.0, 1.0, 0.0);
    let alpha_g = (0.10f32 * 0.10).max(1e-4);
    let qn = |n: Vec3, bits: u32| -> Vec3 {
        let steps = ((1u32 << bits) - 1) as f32;
        let q = |x: f32| -> f32 {
            let u = (x * 0.5 + 0.5).clamp(0.0, 1.0);
            (u * steps).round() / steps * 2.0 - 1.0
        };
        Vec3::new(q(n.x), q(n.y), q(n.z)).normalize()
    };

    // (名称, 缓冲采样数, 法线位宽, 真值去间接)
    let mut out = [0.0f64; 4];
    for (ai, (sp, nbits, nogather)) in [(1usize, 24u32, false), (1, 8, false), (8, 24, false), (1, 24, true)]
        .into_iter()
        .enumerate()
    {
        let gi = render_gi_env(&s, &cam, GiMode::RadN(4), sp, 1u32, &|_, _| Vec3::new(0.0, 0.0, 0.0));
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
                let (hp_w, hn_w, prim_w) = match s.trace(o, r) {
                    Some(h) => (h.p, h.n, h.prim),
                    None => continue,
                };
                let truth = {
                    let a = if prim_w == 0 && sg_of(hp_w) > 0.0 {
                        Vec3::new(ALB, ALB, ALB + 0.01)
                    } else {
                        s.prims[prim_w].albedo
                    };
                    let e = s.sun_irradiance(hp_w, hn_w, 1, &mut rng);
                    let ee = env_at(hp_w, hn_w);
                    let ei = if nogather { Vec3::new(0.0, 0.0, 0.0) } else { s.gather(hp_w, hn_w) };
                    Vec3::new(
                        a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
                        a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
                        a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
                    )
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
                let hn = qn(gi.normal[h.idx], nbits);
                let a = if hp == 0 && sg_of(sp_) > 0.0 {
                    Vec3::new(ALB, ALB, ALB + 0.01)
                } else {
                    s.prims[hp].albedo
                };
                let e = env_at(sp_, hn);
                let b = h.color
                    + Vec3::new(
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
        out[ai] = ss / ts * 100.0;
    }
    (out[0], out[1], out[2], out[3])
}

/// 契约 111：**量化不是主因**：法线降到 8 bit，误差与精确法线相同（相对 ≤1.05）。
#[test]
fn gbuffer_quantization_is_not_the_residual() {
    let (b, q8, _s8, _ng) = q34_probe();
    println!("[contract] 基准 {b:.2}% / 法线8bit {q8:.2}%");
    assert!(b > 3.0 && b < 4.5, "基准不在 3.7% 量级（{b:.2}%）");
    assert!(q8 < b * 1.05, "8bit 法线让误差涨了 5% 以上（{b:.2}% → {q8:.2}%）");
}

/// 契约 112：**缓冲采样只是小头**：1 → 8 spp 只从 3.71% 到 3.43%（92%），改善 <20%。
#[test]
fn buffer_sampling_is_a_small_part_of_the_residual() {
    let (b, _q8, s8, _ng) = q34_probe();
    println!("[contract] 1spp {b:.2}% → 8spp {s8:.2}%（{:.0}%）", s8 / b * 100.0);
    assert!(s8 < b, "8spp 没带来改善（{b:.2}% → {s8:.2}%）");
    assert!(s8 > b * 0.85, "8spp 把误差砍了 15% 以上，那噪声就不是小头了（{s8:.2}%）");
}

/// 契约 113：**缓冲真的带间接**：真值去掉间接后同一批像素差到 88%（≥20× 基准）。
/// （这一条只证明"有"，不证明"两边算法不同"——第 34 格后半段查代码发现两边都用 `scene.gather`。）
#[test]
fn buffer_really_carries_indirect() {
    let (b, _q8, _s8, ng) = q34_probe();
    println!("[contract] 基准 {b:.2}% vs 去间接 {ng:.2}% = {:.1}×", ng / b);
    assert!(ng > b * 20.0, "去间接没把差拉开 20×（{b:.2}% vs {ng:.2}%）");
}

// ---------------------------------------------------------------------------
// 第 35 格：2.86% 的分解
// ---------------------------------------------------------------------------

/// (B1 双线性取色, B2 最近邻取色, R1 精确点重算, R3 精确点重算+64spp 真值)
fn q35_probe() -> (f64, f64, f64, f64) {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::rough::ggx_reflect;
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::{trace_ssr_dir, SsrParams};

    const BW: usize = 160;
    const BH: usize = 120;
    const K: usize = 8;
    const ALB: f32 = 0.05;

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
    let env_at = |p: Vec3, n: Vec3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env_at);
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: Vec3| -> f32 { p.x * ca + p.z * sa };
    let alb_of = |prim: usize, q: Vec3| -> Vec3 {
        if prim == 0 && sg_of(q) > 0.0 { Vec3::new(ALB, ALB, ALB + 0.01) } else { s.prims[prim].albedo }
    };
    let radiance = |q: Vec3, nq: Vec3, prim: usize, spp: usize, rng: &mut Rng| -> Vec3 {
        let a = alb_of(prim, q);
        let e = s.sun_irradiance(q, nq, spp, rng);
        let ei = s.gather(q, nq);
        Vec3::new(
            a.x / std::f32::consts::PI * (e.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ei.z),
        )
    };
    let add_env = |c: Vec3, q: Vec3, nq: Vec3, prim: usize| -> Vec3 {
        let a = alb_of(prim, q);
        let ee = env_at(q, nq);
        c + Vec3::new(
            a.x / std::f32::consts::PI * ee.x,
            a.y / std::f32::consts::PI * ee.y,
            a.z / std::f32::consts::PI * ee.z,
        )
    };
    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1usize, 1u32, &|_, _| Vec3::new(0.0, 0.0, 0.0));
    let prm = SsrParams::default();
    let pn = Vec3::new(0.0, 1.0, 0.0);
    let alpha_g = (0.10f32 * 0.10).max(1e-4);

    let mut out = [0.0f64; 4];
    for ai in 0..4 {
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
                    Some(h) => add_env(radiance(h.p, h.n, h.prim, 64, &mut rng), h.p, h.n, h.prim),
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
                    1 => add_env(gi.rgb[h.idx], exact, hn, hp),
                    2 => add_env(radiance(exact, hn, hp, 8, &mut rng), exact, hn, hp),
                    _ => add_env(radiance(exact, hn, hp, 64, &mut rng), exact, hn, hp),
                };
                sa_ += luma(value) as f64;
                st_ += luma(truth) as f64;
                ok += 1;
            }
            if ok == 0 {
                continue;
            }
            ss += (sa_ - st_).abs();
            ts += st_;
        }
        out[ai] = ss / ts * 100.0;
    }
    (out[0], out[1], out[2], out[3])
}

/// 契约 114：**取色是最大的一块**：双线性 2.86% → 精确点重算 0.97%（R3）。
#[test]
fn screen_color_is_the_biggest_piece() {
    let (b1, _b2, _r1, r3) = q35_probe();
    println!("[contract] B1 双线性 {b1:.2}% / R3 重算 {r3:.2}%");
    assert!(b1 > 2.5 && b1 < 3.3, "双线性臂不在 2.86% 量级（{b1:.2}%）");
    assert!(r3 < 1.2, "精确点重算没进 1.2% 以下（{r3:.2}%）");
    assert!(b1 / r3 > 2.0, "两者的差不到 2×，取色不是主要块（{b1:.2}% vs {r3:.2}%）");
}

/// 契约 115：**双线性跨像素只值 0.18 点**（2.86% → 2.68%）。
#[test]
fn bilinear_resampling_is_a_small_slice() {
    let (b1, b2, _r1, _r3) = q35_probe();
    println!("[contract] 双线性 {b1:.2}% → 最近邻 {b2:.2}%（差 {:.2} 点）", b1 - b2);
    assert!(b1 - b2 < 0.35, "双线性/最近邻差得比预期大（{b1:.2}% vs {b2:.2}%）");
}

/// 契约 116：**求值点（6 mm）只值约 0.2 点**：R1 1.30% vs R2 1.52%。
/// 这里用 R1 与 R3 的差当上界（含 8→64 spp 的采样差）。
#[test]
fn evaluation_point_is_a_small_term() {
    let (_b1, _b2, r1, r3) = q35_probe();
    println!("[contract] R1(8spp) {r1:.2}% / R3(64spp) {r3:.2}%");
    assert!(r1 - r3 < 0.6, "求值点+spp 合起来超过 0.6 点（{r1:.2}% vs {r3:.2}%）");
}

// ---------------------------------------------------------------------------
// 第 36 格：整项重算上屏
// ---------------------------------------------------------------------------

/// (总量, 命中桶, 兜底桶, ms)；mode 0=不重着色 1=只补环境 2=整项重算
fn q36_arm(rg: f32, mode: u8) -> (f64, f64, f64, f64) {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_alb_env, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const TK: usize = 16;
    const ALB: f32 = 0.05;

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
    let env = |p: Vec3, n: Vec3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: Vec3| -> f32 { p.x * ca + p.z * sa };

    let mut shade = |q: Vec3, nq: Vec3, prim: usize, rng: &mut Rng| -> Vec3 {
        let a = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, 1, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        Vec3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };

    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1usize, 1u32, &|_, _| Vec3::new(0.0, 0.0, 0.0));
    let pc = Vec3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (Vec3::new(-6.98, 0.0, -6.98), Vec3::new(4.40, 3.20, 6.98));
    let pn = Vec3::new(0.0, 1.0, 0.0);
    let prm = SsrParams::default();
    let (cube2, _pst) = capture_gi(&s, pc, 64, &mut shade);
    let (pv, _pms, _sk) = planar_view_flip(&cam, &s, Vec3::new(0.0, 0.0, 0.0), pn, &mut shade, 2);

    let mut alb_map = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        alb_map[i] = if sg_of(gi.pos[i]) > 0.0 { ALB } else { luma(s.prims[0].albedo) };
    }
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
        &cam, &s, &gi, &cube2, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m, Some(&pv),
        Some(&map), Some(&alb_map), &mut pan, &env,
    );
    (st.err, st.err_hit, st.err_fb, st.ms)
}

/// 契约 117：**整项重算把总量从 6.95% 打到 1.87%**（B 只补环境是 2.32%）。
#[test]
fn full_shade_beats_env_only_on_screen() {
    let a = q36_arm(0.10, 0);
    let b = q36_arm(0.10, 1);
    let c = q36_arm(0.10, 2);
    println!("[contract] A {:.2}% / B {:.2}% / C {:.2}%", a.0, b.0, c.0);
    assert!(a.0 > b.0 && b.0 > c.0, "三臂没有单调下降：{:.2}/{:.2}/{:.2}", a.0, b.0, c.0);
    assert!(c.0 < 2.1, "整项重算没进 2.1%（{:.2}%）", c.0);
}

/// 契约 118：整项重算在**命中桶**再降 1 点（3.67% → 2.61%）。
#[test]
fn full_shade_helps_hit_bucket() {
    let b = q36_arm(0.10, 1);
    let c = q36_arm(0.10, 2);
    println!("[contract] 命中桶 {:.2}% → {:.2}%", b.1, c.1);
    assert!(c.1 < b.1 - 0.6, "命中桶降不到 0.6 点（{:.2}% → {:.2}%）", b.1, c.1);
}

/// 契约 119：**高粗糙时整项重算白花钱**（rough .40：25.17 → 25.23，差 <0.5 点）。
#[test]
fn full_shade_is_useless_when_rough() {
    let b = q36_arm(0.40, 1);
    let c = q36_arm(0.40, 2);
    println!("[contract] rough.40 {:.2}% vs {:.2}%", b.0, c.0);
    assert!((b.0 - c.0).abs() < 0.5, "高粗糙两支差得不止 0.5 点（{:.2} vs {:.2}）", b.0, c.0);
}

// ---------------------------------------------------------------------------
// 第 37 格：兜底桶是谁
// ---------------------------------------------------------------------------

/// (总量, 兜底桶)；mode 1=纯平面 2=纯探针(天空) 3=纯探针(cube)
fn q37_arm(rg: f32, mode: u8, pv_spp: usize) -> (f64, f64) {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_alb_env, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const TK: usize = 16;
    const ALB: f32 = 0.05;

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
    let env = |p: Vec3, n: Vec3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: Vec3| -> f32 { p.x * ca + p.z * sa };
    let shade_n = |q: Vec3, nq: Vec3, prim: usize, spp: usize, rng: &mut Rng| -> Vec3 {
        let a = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, spp, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        Vec3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };
    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1usize, 1u32, &|_, _| Vec3::new(0.0, 0.0, 0.0));
    let pc = Vec3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (Vec3::new(-6.98, 0.0, -6.98), Vec3::new(4.40, 3.20, 6.98));
    let pn = Vec3::new(0.0, 1.0, 0.0);
    let prm = SsrParams::default();
    let (cube, _st) = {
        let mut sh = |q: Vec3, n: Vec3, pr: usize, rng: &mut Rng| shade_n(q, n, pr, 1, rng);
        capture_gi(&s, pc, 64, &mut sh)
    };
    let cup = {
        let mut sh = |q: Vec3, n: Vec3, pr: usize, rng: &mut Rng| shade_n(q, n, pr, pv_spp, rng);
        planar_view_flip(&cam, &s, Vec3::new(0.0, 0.0, 0.0), pn, &mut sh, 2)
    };
    let mut alb_map = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        alb_map[i] = if sg_of(gi.pos[i]) > 0.0 { ALB } else { luma(s.prims[0].albedo) };
    }
    let map = vec![rg; BW * BH];
    let mut m = MixParams::default();
    m.rough = rg;
    m.cone = 8;
    m.feather_px = 1.0;
    m.truth_cone = TK;
    m.sky_if_up = mode == 2;
    m.planar_w = if mode == 1 { 1.0 } else { 0.0 };
    let mut pan = MirrorPanels::new(BW, BH);
    let mut sh = |q: Vec3, n: Vec3, pr: usize, rng: &mut Rng| shade_n(q, n, pr, 1, rng);
    let st = measure_rough_mix_alb_env(
        &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m, Some(&cup.0),
        Some(&map), Some(&alb_map), &mut pan, &env,
    );
    (st.err, st.err_fb)
}

/// 契约 120：**平面兜底与捕获 spp 无关**（1spp 与 64spp 都 1.34%）。
#[test]
fn planar_fallback_is_not_sampling_noise() {
    let a = q37_arm(0.10, 1, 1);
    let b = q37_arm(0.10, 1, 64);
    println!("[contract] pv1 {:.2}% / pv64 {:.2}%", a.1, b.1);
    assert!((a.1 - b.1).abs() < 0.05, "平面兜底随 spp 变了（{:.2} vs {:.2}）", a.1, b.1);
}

/// 契约 121：**换回探针更差**（1.34% → 1.87%）。
#[test]
fn probe_is_worse_than_planar_here() {
    let p = q37_arm(0.10, 1, 1);
    let q = q37_arm(0.10, 2, 1);
    println!("[contract] 平面 {:.2}% / 探针 {:.2}%", p.1, q.1);
    assert!(q.1 > p.1 + 0.3, "探针没比平面差 0.3 点（{:.2}% vs {:.2}%）", p.1, q.1);
}

/// 契约 122：**平面兜底误差随锥宽单调涨**：rough .02/.05/.10/.20。
#[test]
fn planar_error_scales_with_cone_width() {
    let r2 = q37_arm(0.02, 1, 1).1;
    let r5 = q37_arm(0.05, 1, 1).1;
    let r10 = q37_arm(0.10, 1, 1).1;
    let r20 = q37_arm(0.20, 1, 1).1;
    println!("[contract] .02/.05/.10/.20 → {r2:.2}/{r5:.2}/{r10:.2}/{r20:.2}%");
    assert!(r2 < r5 && r5 < r10 && r10 < r20, "不单调：{r2:.2}/{r5:.2}/{r10:.2}/{r20:.2}");
    assert!(r20 > 5.0 * r10, "rough .20 没比 .10 大 5×（{r20:.2} vs {r10:.2}）");
}

// ---------------------------------------------------------------------------
// 第 38 格：预滤波平面视图（负结果）
// ---------------------------------------------------------------------------

fn q38_blur(src: &[depth_contract::math::Vec3], w: usize, h: usize, sigma: f32) -> Vec<depth_contract::math::Vec3> {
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

/// (总量, 兜底桶)
fn q38_arm(rg: f32, sigma: f32) -> (f64, f64) {
    use depth_contract::gi::{luma, render_gi_env, GiMode, GiScene, Rng};
    use depth_contract::hybrid::{measure_rough_mix_alb_env, MixParams};
    use depth_contract::ibl as I;
    use depth_contract::math::Vec3;
    use depth_contract::probe::{self as P, Aabb, Variant};
    use depth_contract::reflprobe::{capture_gi, planar_view_flip, MirrorPanels};
    use depth_contract::scene::{base_camera, Scene};
    use depth_contract::ssr::SsrParams;

    const BW: usize = 160;
    const BH: usize = 120;
    const F0: f32 = 0.04;
    const TK: usize = 16;
    const ALB: f32 = 0.05;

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
    let env = |p: Vec3, n: Vec3| grid.at(p, n);
    let mut s = GiScene::corner_detail(1);
    s.gather_cull = 0.0;
    s.build_bounce_env(1, 4, &env);
    let ca = (30.0f32).to_radians().cos();
    let sa = (30.0f32).to_radians().sin();
    let sg_of = |p: Vec3| -> f32 { p.x * ca + p.z * sa };
    let shade_n = |q: Vec3, nq: Vec3, prim: usize, spp: usize, rng: &mut Rng| -> Vec3 {
        let a = s.prims[prim].albedo;
        let e = s.sun_irradiance(q, nq, spp, rng);
        let ee = env(q, nq);
        let ei = s.gather(q, nq);
        Vec3::new(
            a.x / std::f32::consts::PI * (e.x + ee.x + ei.x),
            a.y / std::f32::consts::PI * (e.y + ee.y + ei.y),
            a.z / std::f32::consts::PI * (e.z + ee.z + ei.z),
        )
    };
    let cam = base_camera(BW, BH);
    let gi = render_gi_env(&s, &cam, GiMode::RadN(4), 1usize, 1u32, &|_, _| Vec3::new(0.0, 0.0, 0.0));
    let pc = Vec3::new(0.0, 1.20, 0.0);
    let (bmin, bmax) = (Vec3::new(-6.98, 0.0, -6.98), Vec3::new(4.40, 3.20, 6.98));
    let pn = Vec3::new(0.0, 1.0, 0.0);
    let prm = SsrParams::default();
    let (cube, _st) = {
        let mut sh = |q: Vec3, n: Vec3, pr: usize, rng: &mut Rng| shade_n(q, n, pr, 1, rng);
        capture_gi(&s, pc, 64, &mut sh)
    };
    let pv0 = {
        let mut sh = |q: Vec3, n: Vec3, pr: usize, rng: &mut Rng| shade_n(q, n, pr, 1, rng);
        let (v, _a, _b) = planar_view_flip(&cam, &s, Vec3::new(0.0, 0.0, 0.0), pn, &mut sh, 2);
        v
    };
    let pv = q38_blur(&pv0, BW, BH, sigma);
    let mut alb_map = vec![0.0f32; BW * BH];
    for i in 0..BW * BH {
        alb_map[i] = if sg_of(gi.pos[i]) > 0.0 { ALB } else { luma(s.prims[0].albedo) };
    }
    let map = vec![rg; BW * BH];
    let mut m = MixParams::default();
    m.rough = rg;
    m.cone = 8;
    m.feather_px = 1.0;
    m.truth_cone = TK;
    m.planar_w = 1.0;
    m.sky_if_up = false;
    let mut pan = MirrorPanels::new(BW, BH);
    let mut sh = |q: Vec3, n: Vec3, pr: usize, rng: &mut Rng| shade_n(q, n, pr, 1, rng);
    let st = measure_rough_mix_alb_env(
        &cam, &s, &gi, &cube, pc, bmin, bmax, &mut sh, 0, pn, 0.9, F0, &prm, &m, Some(&pv),
        Some(&map), Some(&alb_map), &mut pan, &env,
    );
    (st.err, st.err_fb)
}

/// 契约 123：**预滤波对兜底桶无效**（rough .10：sigma 0 → 8 px，误差不动）。
#[test]
fn prefiltering_planar_does_nothing() {
    let a = q38_arm(0.10, 0.0);
    let b = q38_arm(0.10, 8.0);
    println!("[contract] sigma0 {:.2}% / sigma8 {:.2}%", a.1, b.1);
    assert!((a.1 - b.1).abs() < 0.2, "预滤波居然改变了兜底桶（{:.2} → {:.2}）", a.1, b.1);
}

/// 契约 124：**高粗糙更救不动**（rough .20：sigma 0 vs 16 px，差 <0.4 点且仍 >10%）。
#[test]
fn prefiltering_cannot_save_rough_surfaces() {
    let a = q38_arm(0.20, 0.0);
    let b = q38_arm(0.20, 16.0);
    println!("[contract] rough.20 sigma0 {:.2}% / sigma16 {:.2}%", a.1, b.1);
    assert!((a.1 - b.1).abs() < 0.4, "预滤波在 .20 上起了作用（{:.2} → {:.2}）", a.1, b.1);
    assert!(b.1 > 10.0, "rough .20 兜底桶意外降到 10% 以下（{:.2}%）", b.1);
}

/// 读 out/q39.csv 的某项（格式 rough,item,value）
fn q39_read(rg: &str, item: &str) -> f64 {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("out/q39.csv");
    let txt = std::fs::read_to_string(&path).expect("先跑 `depth-contract out q39` 生成 out/q39.csv");
    for line in txt.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        if f.len() == 3 && f[0] == rg && f[1] == item {
            return f[2].trim().parse().unwrap_or(f64::NAN);
        }
    }
    f64::NAN
}

/// 契约 125：**低粗糙平面几乎不偏**（rough .10：中位比值 1.000，偏暗像素 <15%）。
#[test]
fn planar_is_unbiased_at_low_rough() {
    let p50 = q39_read("0.10", "ratio_p50");
    let below = q39_read("0.10", "frac_below");
    println!("[contract] rough.10 p50 {p50:.3} / 偏暗占比 {below:.1}%");
    assert!((p50 - 1.0).abs() < 0.02, "中位比值偏离 1.0 超过 2%（{p50:.3}）");
    assert!(below < 0.15, "偏暗像素超过 15%（{below:.1}%）");
}

/// 契约 126：**高粗糙系统性偏暗**（rough .35：均值比值 <0.85，偏暗像素 >70%）。
#[test]
fn planar_goes_dark_at_high_rough() {
    let mean = q39_read("0.35", "ratio_mean");
    let below = q39_read("0.35", "frac_below");
    println!("[contract] rough.35 均值 {mean:.3} / 偏暗占比 {below:.1}%");
    assert!(mean < 0.85, "rough .35 均值没掉到 0.85 以下（{mean:.3}）");
    assert!(below > 0.70, "偏暗像素不到 70%（{below:.1}%）");
}

/// 读 out/q40.csv 的误差（行格式：rough-类名-g{0|1},n_px,err_pct）
fn q40_err(rg: &str, cls: &str, g: u8) -> (f64, f64) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("out/q40.csv");
    let txt = std::fs::read_to_string(&path).expect("先跑 `depth-contract out q40` 生成 out/q40.csv");
    for line in txt.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        if f.len() == 3 && f[0] == format!("{rg}-{cls}-g{g}") {
            return (f[1].trim().parse().unwrap_or(0.0), f[2].trim().parse().unwrap_or(f64::NAN));
        }
    }
    (0.0, f64::NAN)
}

/// 契约 127：**平面在"撞方块"上错得离谱、在"撞天空"上几乎不错**。
/// 兜底桶只覆盖后者，所以 1.34% 不是"平面普遍不准"，而是"天空掠射那一小块"。
#[test]
fn planar_fails_on_geometry_but_not_on_sky() {
    let (nb, eb) = q40_err("0.10", "方块", 0);
    let (ns, es) = q40_err("0.10", "天空", 0);
    println!("[contract] 方块 {nb}px {eb:.2}% / 天空 {ns}px {es:.2}%");
    assert!(nb > 1000.0 && ns > 1000.0, "样本不足（方块 {nb} / 天空 {ns}）");
    assert!(eb > 30.0, "方块类误差没到 30%（{eb:.2}%）");
    assert!(es < 2.0, "天空类误差超过 2%（{es:.2}%）");
}

/// 契约 128：**天空掠射才是兜底桶里相对差的那块**（rough .20：掠射 13.02% vs 非掠射 3.37%）。
#[test]
fn grazing_sky_is_the_worst_part_of_fallback() {
    let (_n0, e0) = q40_err("0.20", "天空", 0);
    let (_n1, e1) = q40_err("0.20", "天空", 1);
    println!("[contract] 天空非掠射 {e0:.2}% / 掠射 {e1:.2}%");
    assert!(e1 > 3.0 * e0, "掠射没比非掠射差 3×（{e1:.2}% vs {e0:.2}%）");
}

/// 读 out/q41.csv：行格式 rough,src,mix,err_pct,err_fb,ms
fn q41_err(rg: &str, src: &str, mix: &str) -> f64 {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("out/q41.csv");
    let txt = std::fs::read_to_string(&path).expect("先跑 `depth-contract out q41` 生成 out/q41.csv");
    for line in txt.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        if f.len() == 6 && f[0] == rg && f[1] == src && f[2] == mix {
            return f[4].trim().parse().unwrap_or(f64::NAN);
        }
    }
    f64::NAN
}

/// 契约 129：**掠射天空项两种源都无效**（rough .10：base 1.34%，cube/env 各档全 1.34%）。
#[test]
fn grazing_sky_patch_has_no_effect() {
    let base = q41_err("0.10", "关", "0.00");
    let c1 = q41_err("0.10", "cube", "1.00");
    let e1 = q41_err("0.10", "env", "1.00");
    println!("[contract] base {base:.2} / cube1.0 {c1:.2} / env1.0 {e1:.2}");
    assert!((c1 - base).abs() < 0.06, "cube 掠射项居然改变了兜底桶（{base:.2} → {c1:.2}）");
    assert!((e1 - base).abs() < 0.06, "env 掠射项居然改变了兜底桶（{base:.2} → {e1:.2}）");
}

/// 契约 130：**高粗糙同样无救**（rough .20：base 11.44%，两源 1.0 档仍在 11.4% 量级）。
#[test]
fn grazing_sky_patch_fails_on_rough_too() {
    let base = q41_err("0.20", "关", "0.00");
    let c1 = q41_err("0.20", "cube", "1.00");
    let e1 = q41_err("0.20", "env", "1.00");
    println!("[contract] rough.20 base {base:.2} / cube {c1:.2} / env {e1:.2}");
    assert!(base > 10.0 && c1 > 10.0 && e1 > 10.0, "高粗糙兜底桶异常（{base:.2}/{c1:.2}/{e1:.2}）");
}

/// 读 out/q42.csv：行格式 rough,n,err_pct,rays_ms
fn q42_err(rg: &str, n: &str) -> f64 {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("out/q42.csv");
    let txt = std::fs::read_to_string(&path).expect("先跑 `depth-contract out q42` 生成 out/q42.csv");
    for line in txt.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        if f.len() == 4 && f[0] == rg && f[1] == n {
            return f[2].trim().parse().unwrap_or(f64::NAN);
        }
    }
    f64::NAN
}

/// 契约 131：**低粗糙下多方向兜底打不过平面**（rough .10：N=8 是 1.78%，平面是 1.34%）。
#[test]
fn multi_dir_loses_to_planar_at_low_rough() {
    let a = q42_err("0.10", "8");
    println!("[contract] rough.10 N=8 {a:.2}%（平面基准 1.34%）");
    assert!(a > 1.2, "多方向兜底意外低于 1.2%（{a:.2}%）");
}

/// 契约 132：**高粗糙下多方向优于平面**（rough .20：N=8 是 5.56%，平面是 11.44%）。
#[test]
fn multi_dir_wins_at_high_rough() {
    let a = q42_err("0.20", "8");
    println!("[contract] rough.20 N=8 {a:.2}%（平面基准 11.44%）");
    assert!(a < 7.0, "多方向在高粗糙没进 7%（{a:.2}%）");
}

/// 读 out/q43.csv：行格式 rough,fbn,err_pct,err_hit,err_fb,ms
fn q43_err(rg: &str, fbn: &str, col: usize) -> f64 {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("out/q43.csv");
    let txt = std::fs::read_to_string(&path).expect("先跑 `depth-contract out q43` 生成 out/q43.csv");
    for line in txt.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        if f.len() == 6 && f[0] == rg && f[1] == fbn {
            return f[col].trim().parse().unwrap_or(f64::NAN);
        }
    }
    f64::NAN
}

/// 契约 133：**rough .35 时多方向兜底把桶内误差降 6 点**（22.49% → 16.24%）。
#[test]
fn multi_dir_helps_only_when_lobe_is_wide() {
    let a = q43_err("0.35", "0", 4);
    let b = q43_err("0.35", "8", 4);
    println!("[contract] rough.35 桶内 {a:.2}% → {b:.2}%");
    assert!(a - b > 5.0, "多方向在 .35 上降不到 5 点（{a:.2} → {b:.2}）");
}

/// 契约 134：**rough .20 时反而更差**（9.22% → 12.57%）。
#[test]
fn multi_dir_hurts_at_mid_rough() {
    let a = q43_err("0.20", "0", 4);
    let b = q43_err("0.20", "8", 4);
    println!("[contract] rough.20 桶内 {a:.2}% → {b:.2}%");
    assert!(b > a + 1.0, "rough .20 上多方向没有变差（{a:.2} → {b:.2}）");
}

/// 读 out/q44.csv：行格式 rough,arm,fbn,strat,seed,err_pct,err_hit,err_fb,ms
fn q44_err(rg: &str, arm: &str, col: usize) -> f64 {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("out/q44.csv");
    let txt = std::fs::read_to_string(&path).expect("先跑 `depth-contract out q44` 生成 out/q44.csv");
    for line in txt.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        if f.len() == 9 && f[0] == rg && f[1] == arm {
            return f[col].trim().parse().unwrap_or(f64::NAN);
        }
    }
    f64::NAN
}

/// 契约 135：**随机多方向在 rough .20 上不随 N 收敛**（N=8 → 64：11.10% → 10.91%，差 0.19 点）。
/// 这是"重尾积分"的直接证据：加采样数买不到收敛，所以这不是平均噪声，是估计器本身的偏置。
#[test]
fn random_multi_dir_does_not_converge() {
    let a = q44_err("0.20", "r8", 7);
    let b = q44_err("0.20", "r64", 7);
    println!("[contract] rough.20 随机：N=8 {a:.2}% / N=64 {b:.2}%");
    assert!((a - b).abs() < 0.6, "随机臂居然随 N 收敛了（{a:.2} → {b:.2}）");
}

/// 契约 136：**随机臂在 4 个种子上几乎不动**（11.07–11.13%，极差 0.06 点）。
/// 种子稳定 + N 不收敛 ⇒ 那个 ~10.7% 是**系统性偏差**，不是采样抖动。
#[test]
fn random_multi_dir_is_seed_stable() {
    let v = ["r8", "r8b", "r8c", "r8d"].map(|a| q44_err("0.20", a, 7));
    let hi = v.iter().cloned().fold(f64::MIN, f64::max);
    let lo = v.iter().cloned().fold(f64::MAX, f64::min);
    println!("[contract] rough.20 四种子：{v:?} 极差 {:.2} 点", hi - lo);
    assert!(hi - lo < 0.5, "随机臂随种子漂得太多（极差 {:.2}）", hi - lo);
}

/// 契约 137：**分层采样把 rough .35 的兜底桶从 15.6% 压到 10.1%**（同一锥、同样 8 条射线）。
/// 这是本格唯一的正结果：不加射线、只换采样点，就买到 5.5 点。
#[test]
fn stratified_beats_random_at_wide_lobe() {
    let a = q44_err("0.35", "r8", 7);
    let b = q44_err("0.35", "s8", 7);
    println!("[contract] rough.35 随机 {a:.2}% → 分层 {b:.2}%");
    assert!(a > 15.0 && b < 11.0, "分层没把 .35 压进 11%（{a:.2} → {b:.2}）");
}

/// 契约 138：**分层之后 rough .20 追平探针**（8.51% vs 8.58%，差 0.07 点）。
/// 探针便宜（107 ms vs 170 ms），所以 .20 档仍然是探针赢；分层只在宽锥值钱。
#[test]
fn stratified_only_ties_probe_at_mid_rough() {
    let a = q44_err("0.20", "probe", 7);
    let b = q44_err("0.20", "s8", 7);
    println!("[contract] rough.20 探针 {a:.2}% / 分层 8 条 {b:.2}%");
    assert!((a - b).abs() < 0.6, "分层在 .20 上与探针差得太多（{a:.2} vs {b:.2}）");
}

/// 契约 139：**低粗糙下多方向（哪怕分层）仍然输给平面**（1.86% vs 平面 1.34%）。
/// 分工判据第四次被同一组数钉住：.10 只认平面。
#[test]
fn stratified_still_loses_to_planar_at_low_rough() {
    let b = q44_err("0.10", "s8", 7);
    println!("[contract] rough.10 分层 8 条 {b:.2}%（平面基准 1.34%）");
    assert!(b > 1.6, "分层多方向意外低于 1.6%（{b:.2}%）");
}

/// 读 out/q45ray.csv：行格式 view,rough,tries,att,rej_vm_pct,rej_up_pct,fail_pct,fail_px_pct
fn q45ray(view: &str, rg: &str, tries: &str, col: usize) -> f64 {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("out/q45ray.csv");
    let txt = std::fs::read_to_string(&path).expect("先跑 `depth-contract out q45` 生成 out/q45ray.csv");
    for line in txt.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        if f.len() == 8 && f[0] == view && f[1] == rg && f[2] == tries {
            return f[col].trim().parse().unwrap_or(f64::NAN);
        }
    }
    f64::NAN
}

/// 读 out/q45.csv：行格式 rough,arm,fbn,tries,failprobe,strat,err_pct,err_hit,err_fb,ms
fn q45_err(rg: &str, arm: &str, col: usize) -> f64 {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("out/q45.csv");
    let txt = std::fs::read_to_string(&path).expect("先跑 `depth-contract out q45` 生成 out/q45.csv");
    for line in txt.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        if f.len() == 10 && f[0] == rg && f[1] == arm {
            return f[col].trim().parse().unwrap_or(f64::NAN);
        }
    }
    f64::NAN
}

/// 契约 140：**同一采样器，正入射拒绝 0%、真实视线拒绝 99.4%**。
/// 这条把"采样器坏了"和"传进去的 v 反了"分开：算法本身在正入射下毫无问题。
#[test]
fn cone_is_rejected_only_under_real_view() {
    let a = q45ray("normal", "0.20", "8", 4);
    let b = q45ray("scene", "0.20", "8", 4);
    println!("[contract] 背面拒绝率：正入射 {a:.2}% / 真实视线 {b:.2}%");
    assert!(a < 1.0, "正入射下拒绝率不是 0（{a:.2}%）");
    assert!(b > 95.0, "真实视线下拒绝率不到 95%（{b:.2}%）");
}

/// 契约 141：**地面上 8 次重采有 95.3% 全失败**（退回镜面方向）。
#[test]
fn cone_sampling_almost_always_fails_on_floor() {
    let a = q45ray("scene", "0.20", "8", 6);
    println!("[contract] 地面镜 8 次重采全失败 {a:.2}%");
    assert!(a > 90.0, "全失败率不到 90%（{a:.2}%）");
}

/// 契约 142：**多给重采反而更差**：.20 兜底桶 11.10% → 28.87%（tries 32）。
/// 因为失败率下降后，那 0.6% "钻进地面"的极端射线开始占多数。
#[test]
fn more_retries_make_it_worse() {
    let a = q45_err("0.20", "r8", 8);
    let b = q45_err("0.20", "r8t32", 8);
    println!("[contract] rough.20 tries 8 → 32：{a:.2}% → {b:.2}%");
    assert!(b > a + 10.0, "重采没有变差（{a:.2} → {b:.2}）");
}

/// 契约 143：**给到 64 次重采更糟**：.20 兜底桶 44.60%。
#[test]
fn even_more_retries_are_even_worse() {
    let a = q45_err("0.20", "r8t64", 8);
    println!("[contract] rough.20 tries 64：{a:.2}%");
    assert!(a > 33.0, "tries=64 没继续变差（{a:.2}%）");
}

/// 契约 144：**失败改走探针是"换一种错"，不是修好**：.20 变好（11.10→8.76）、.35 变差（15.64→20.34）。
#[test]
fn fail_to_probe_trades_one_error_for_another() {
    let a = q45_err("0.20", "r8", 8);
    let b = q45_err("0.20", "r8p", 8);
    let c = q45_err("0.35", "r8", 8);
    let d = q45_err("0.35", "r8p", 8);
    println!("[contract] .20 {a:.2}→{b:.2}%，.35 {c:.2}→{d:.2}%");
    assert!(b < a - 1.0, ".20 上失败走探针没变好（{a:.2} → {b:.2}）");
    assert!(d > c + 2.0, ".35 上失败走探针没变差（{c:.2} → {d:.2}）");
}

/// 读 out/q46ray.csv：行格式 rough,mode,fail_pct,mean_ang_deg,npx
fn q46ray(rg: &str, mode: &str, col: usize) -> f64 {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("out/q46ray.csv");
    let txt = std::fs::read_to_string(&path).expect("先跑 `depth-contract out q46` 生成 out/q46ray.csv");
    for line in txt.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        if f.len() == 5 && f[0] == rg && f[1] == mode {
            return f[col].trim().parse().unwrap_or(f64::NAN);
        }
    }
    f64::NAN
}

/// 读 out/q46.csv：行格式 rough,arm,tfix,ffix,fbn,err_pct,err_hit,err_fb,ms
fn q46_err(rg: &str, arm: &str, col: usize) -> f64 {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("out/q46.csv");
    let txt = std::fs::read_to_string(&path).expect("先跑 `depth-contract out q46` 生成 out/q46.csv");
    for line in txt.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        if f.len() == 9 && f[0] == rg && f[1] == arm {
            return f[col].trim().parse().unwrap_or(f64::NAN);
        }
    }
    f64::NAN
}

/// 契约 145：**入射语义把采点失败率从 95.46% 打到 0.00%**（rough .20，地面镜真实视线）。
/// 同一 alpha、同一重采上限，只换两条判据的方向。
#[test]
fn incoming_semantics_never_fails() {
    let a = q46ray("0.20", "old", 2);
    let b = q46ray("0.20", "in", 2);
    println!("[contract] 采点全失败率：旧 {a:.2}% → 入射 {b:.2}%");
    assert!(a > 90.0, "旧判据失败率没到 90%（{a:.2}%）");
    assert!(b < 0.5, "入射语义仍有失败（{b:.2}%）");
}

/// 契约 146：**rough .20 兜底桶 11.10% → 0.30%**（两端同时修）。
#[test]
fn fixing_sign_collapses_mid_rough_fallback() {
    let a = q46_err("0.20", "old8", 7);
    let b = q46_err("0.20", "fix8", 7);
    println!("[contract] rough.20 兜底桶 {a:.2}% → {b:.2}%");
    assert!(a > 8.0 && b < 1.0, "兜底桶没塌下去（{a:.2} → {b:.2}）");
}

/// 契约 147：**rough .35 兜底桶 15.64% → 0.50%**——宽锥收益最大的一格。
#[test]
fn fixing_sign_collapses_wide_lobe_fallback() {
    let a = q46_err("0.35", "old8", 7);
    let b = q46_err("0.35", "fix8", 7);
    println!("[contract] rough.35 兜底桶 {a:.2}% → {b:.2}%");
    assert!(a > 12.0 && b < 1.0, "宽锥兜底桶没塌下去（{a:.2} → {b:.2}）");
}

/// 契约 148：**rough .10 兜底桶 2.22% → 0.24%，反超平面基准 1.34%**。
#[test]
fn fixing_sign_beats_planar_at_low_rough() {
    let b = q46_err("0.10", "fix8", 7);
    println!("[contract] rough.10 兜底桶修复后 {b:.2}%（平面基准 1.34%）");
    assert!(b < 0.5, "低粗糙兜底桶没进 0.5%（{b:.2}%）");
}

/// 契约 149：**只修一端会更糟**（.35：只修真值 58.22%、只修兜底 36.13%，两端全修 0.50%）。
/// 钉死一条工程纪律：真值与近似必须共享同一套采点语义，改一半等于换了个参照系。
#[test]
fn fixing_only_one_side_makes_it_worse() {
    let a = q46_err("0.35", "tfix", 7);
    let b = q46_err("0.35", "ffix", 7);
    let c = q46_err("0.35", "fix8", 7);
    println!("[contract] .35 只修真值 {a:.2}% / 只修兜底 {b:.2}% / 两端修 {c:.2}%");
    assert!(a > 30.0 && b > 25.0 && c < 1.0, "半修没有明显变糟（{a:.2}/{b:.2}/{c:.2}）");
}

/// 读 out/q47.csv：行格式 rough,arm,reshade,full_shade,fbn,fb_switch,err_pct,err_hit,err_fb,ms
fn q47_err(rg: &str, arm: &str, col: usize) -> f64 {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("out/q47.csv");
    let txt = std::fs::read_to_string(&path).expect("先跑 `depth-contract out q47` 生成 out/q47.csv");
    for line in txt.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        if f.len() == 10 && f[0] == rg && f[1] == arm {
            return f[col].trim().parse().unwrap_or(f64::NAN);
        }
    }
    f64::NAN
}

/// 契约 150：**rough .10 端到端 6.15% → 0.87%**（命中桶 14.40% → 1.47%）。
#[test]
fn end_to_end_breaks_one_percent_at_low_rough() {
    let a = q47_err("0.10", "cone", 6);
    let b = q47_err("0.10", "full", 6);
    println!("[contract] rough.10 端到端 {a:.2}% → {b:.2}%");
    assert!(a > 5.0 && b < 1.0, "没进 1%（{a:.2} → {b:.2}）");
}

/// 契约 151：**rough .20 端到端 6.08% → 1.24%**。
#[test]
fn end_to_end_breaks_one_and_a_half_at_mid_rough() {
    let a = q47_err("0.20", "plain", 6);
    let b = q47_err("0.20", "full", 6);
    println!("[contract] rough.20 端到端 {a:.2}% → {b:.2}%");
    assert!(a > 5.0 && b < 1.5, "没进 1.5%（{a:.2} → {b:.2}）");
}

/// 契约 152：**rough .35 端到端 5.86% → 2.26%**（宽锥最差的一档）。
#[test]
fn end_to_end_halves_wide_lobe() {
    let a = q47_err("0.35", "plain", 6);
    let b = q47_err("0.35", "full", 6);
    println!("[contract] rough.35 端到端 {a:.2}% → {b:.2}%");
    assert!(a > 5.0 && b < 2.5, "宽锥没进 2.5%（{a:.2} → {b:.2}）");
}

/// 契约 153：**整项重算仍比"只补环境"值 0.4 点以上**（.20 1.70 → 1.24、.35 2.69 → 2.26）。
#[test]
fn full_resahde_beats_env_patch() {
    let a = q47_err("0.20", "reshade", 6);
    let b = q47_err("0.20", "full", 6);
    let c = q47_err("0.35", "reshade", 6);
    let d = q47_err("0.35", "full", 6);
    println!("[contract] 只补环境 vs 整项算：.20 {a:.2}→{b:.2}，.35 {c:.2}→{d:.2}");
    assert!(a - b > 0.2, ".20 上整项算不值 0.2 点（{a:.2} → {b:.2}）");
    assert!(c - d > 0.2, ".35 上整项算不值 0.2 点（{c:.2} → {d:.2}）");
}

/// 契约 154：**修好符号之后，.10 上"锥"与"平面"几乎等价**（0.24% vs 0.23%）。
/// 第 23–44 格辛苦争来的分工判据，在符号修好后失去意义：低粗糙两者都对，取舍只看成本。
#[test]
fn cone_and_planar_become_equivalent_at_low_rough() {
    let a = q47_err("0.10", "cone", 8);
    let b = q47_err("0.10", "planar", 8);
    println!("[contract] rough.10 兜底桶：锥 {a:.2}% / 平面 {b:.2}%");
    assert!((a - b).abs() < 0.3, "锥和平面不再等价（{a:.2} vs {b:.2}）");
}

/// 读 out/q48.csv：行格式 rough,arm,full_sun,px_center,err_pct,err_hit,err_fb,ms
fn q48_err(rg: &str, arm: &str, col: usize) -> f64 {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("out/q48.csv");
    let txt = std::fs::read_to_string(&path).expect("先跑 `depth-contract out q48` 生成 out/q48.csv");
    for line in txt.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        if f.len() == 8 && f[0] == rg && f[1] == arm {
            return f[col].trim().parse().unwrap_or(f64::NAN);
        }
    }
    f64::NAN
}

/// 读 out/q48tk.csv：行格式 rough,truth_tk,err_pct,err_hit,err_fb,ms
fn q48tk(rg: &str, tk: &str, col: usize) -> f64 {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("out/q48tk.csv");
    let txt = std::fs::read_to_string(&path).expect("先跑 `depth-contract out q48` 生成 out/q48tk.csv");
    for line in txt.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        if f.len() == 6 && f[0] == rg && f[1] == tk {
            return f[col].trim().parse().unwrap_or(f64::NAN);
        }
    }
    f64::NAN
}

/// 契约 155：**把 full_shade 的太阳样本从 8 抬到 64，命中桶一动不动**（1.47/1.46/1.48%）。
/// 第 35 格把"太阳 spp"列为残余来源之一，这里证伪：那 0.33 点早在补环境阶段就被吃掉了。
#[test]
fn more_sun_samples_buy_nothing() {
    let a = q48_err("0.10", "s8", 5);
    let b = q48_err("0.10", "s64", 5);
    println!("[contract] rough.10 太阳 8 → 64：{a:.2}% → {b:.2}%");
    assert!((a - b).abs() < 0.15, "太阳样本居然动了命中桶（{a:.2} → {b:.2}）");
}

/// 契约 156：**求值点改成像素中心不会更好**（1.47% → 1.51%）。
#[test]
fn pixel_center_is_not_better_than_hit_point() {
    let a = q48_err("0.10", "s64", 5);
    let b = q48_err("0.10", "s64px", 5);
    println!("[contract] rough.10 命中点 {a:.2}% / 像素中心 {b:.2}%");
    assert!(b >= a - 0.02, "像素中心意外更好（{a:.2} → {b:.2}）");
}

/// 契约 157：**真值从 64 抬到 256，.20 命中桶 1.75% → 1.34%**：残余里有 0.4 点是参照自己没收敛。
#[test]
fn reference_convergence_is_part_of_the_residual() {
    let a = q48tk("0.20", "64", 3);
    let b = q48tk("0.20", "256", 3);
    println!("[contract] rough.20 命中桶：TK64 {a:.2}% / TK256 {b:.2}%");
    assert!(a - b > 0.2, "抬高真值没有改善（{a:.2} → {b:.2}）");
}

/// 契约 158：**收敛到 TK=256 之后，.20 端到端 1.08%**——这是当前路线的地板。
#[test]
fn converged_reference_puts_mid_rough_near_one_percent() {
    let a = q48tk("0.20", "256", 2);
    println!("[contract] rough.20 TK256 端到端 {a:.2}%");
    assert!(a < 1.1, "收敛真值下端到端没进 1.1%（{a:.2}%）");
}

/// 读 out/q49.csv：rough,arm,oracle,cone,truth_tk,sun,same_stream,err_pct,err_hit,err_fb,
/// hpos_p50_mm,hpos_p95_mm,prim_bad_pct,miss,n_ray,ms,inner_pct,edge_pct
fn q49(rg: &str, arm: &str, col: usize) -> f64 {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("out/q49.csv");
    let txt = std::fs::read_to_string(&path).expect("先跑 `depth-contract out q49` 生成 out/q49.csv");
    for line in txt.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        if f.len() == 18 && f[0] == rg && f[1] == arm {
            return f[col].trim().parse().unwrap_or(f64::NAN);
        }
    }
    f64::NAN
}

/// 契约 159：**SSR 命中点的几何误差是量出来的**：p50 4–9 mm、p95 12–25 mm（第 32 格只是估计）。
#[test]
fn ssr_hit_point_is_millimetres_off() {
    let p50 = q49("0.10", "全换", 10);
    let p95 = q49("0.10", "全换", 11);
    println!("[contract] 命中点偏差 p50 {p50:.1} mm / p95 {p95:.1} mm");
    assert!((4.0..9.0).contains(&p50), "p50 出了 4–9 mm（{p50:.1}）");
    assert!((12.0..25.0).contains(&p95), "p95 出了 12–25 mm（{p95:.1}）");
}

/// 契约 160：**图元错位只有千分之一量级**（0.1%），它不是命中桶的主项。
#[test]
fn primitive_mismatch_is_rare() {
    let bad = q49("0.10", "全换", 12);
    println!("[contract] 图元不一致 {bad:.2}%");
    assert!(bad < 1.0, "图元不一致超过 1%（{bad:.2}%）");
}

/// 契约 161：**把几何全换成真值只值 0.05–0.2 点**：命中桶的残余不是几何。
#[test]
fn true_geometry_buys_only_a_fraction_of_a_point() {
    let base = q49("0.10", "基线", 8);
    let oracle = q49("0.10", "全换", 8);
    println!("[contract] 命中桶 基线 {base:.2}% → 真几何 {oracle:.2}%");
    let gain = base - oracle;
    assert!((0.05..0.2).contains(&gain), "真几何的收益出了 0.05–0.2 点（{gain:.2}）");
}

/// 契约 162：**两端一起抬采样才把命中桶压到 1% 附近**：K=64/TK=256 时 .10 < 1.1%、.20 < 1.25%。
#[test]
fn both_ends_sampled_hard_reach_one_percent() {
    let a = q49("0.10", "c64tk256", 8);
    let b = q49("0.20", "c64tk256", 8);
    println!("[contract] K64/TK256 命中桶：.10 {a:.2}% / .20 {b:.2}%");
    assert!(a < 1.1, ".10 没进 1.1%（{a:.2}%）");
    assert!(b < 1.25, ".20 没进 1.25%（{b:.2}%）");
}

/// 契约 163：**着色函数没有系统性偏差**：用真值那条 `shade` 重现不出改善（差值的绝对值 < 0.15 点）。
#[test]
fn shading_function_carries_no_bias() {
    let base = q49("0.10", "基线", 8);
    let same = q49("0.10", "真几何原着色", 8);
    println!("[contract] 基线 {base:.2}% / 真几何+真着色 {same:.2}%");
    assert!((base - same).abs() < 0.15, "真着色臂与基线差了 {:.2} 点", (base - same).abs());
}

/// 读 out/q50.csv：rough,arm,strat,cone,truth_tk,err_pct,err_hit,err_fb,ms,inner_pct,edge_pct
fn q50(rg: &str, arm: &str, col: usize) -> f64 {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("out/q50.csv");
    let txt = std::fs::read_to_string(&path).expect("先跑 `depth-contract out q50` 生成 out/q50.csv");
    for line in txt.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        if f.len() == 11 && f[0] == rg && f[1] == arm {
            return f[col].trim().parse().unwrap_or(f64::NAN);
        }
    }
    f64::NAN
}

/// 契约 164：**入射语义的分层采样在 .10 上买不到东西**（1.47% → 1.55%，反而更差）。
/// 第 44 格"分层赢 5.5 点"是在坏采样器上测的，这里在修好的采样器上重做，收益为零。
#[test]
fn stratification_is_worthless_on_the_fixed_sampler() {
    let a = q50("0.10", "基线", 6);
    let b = q50("0.10", "两端分层", 6);
    println!("[contract] 命中桶 基线 {a:.2}% / 两端分层 {b:.2}%");
    assert!((a - b).abs() < 0.15, "分层动了命中桶（{a:.2} → {b:.2}）");
}

/// 契约 165：**只有近似端分层同样不动**（1.47% → 1.47%）—— 说明噪声不是"近似端采样不够散"。
#[test]
fn stratifying_only_the_approximation_changes_nothing() {
    let a = q50("0.10", "基线", 6);
    let b = q50("0.10", "只近似分层", 6);
    println!("[contract] 只近似分层 {a:.2}% → {b:.2}%");
    assert!((a - b).abs() < 0.05, "只近似分层动了（{a:.2} → {b:.2}）");
}

/// 契约 166：**分层救不了小 K**：K=4 分层 1.63%，比 K=8 随机（1.47%）还差 0.16 点。
#[test]
fn stratification_cannot_rescue_four_rays() {
    let k4 = q50("0.10", "两端分层K4", 6);
    let base = q50("0.10", "基线", 6);
    println!("[contract] K4 分层 {k4:.2}% vs K8 随机 {base:.2}%");
    assert!(k4 > base + 0.1, "K4 分层居然没更差（{k4:.2} vs {base:.2}）");
}

/// 契约 167：**分层在 .35 有一点点用，但不到 0.2 点**（2.52% → 2.47%/2.39%）。
#[test]
fn stratification_at_wide_cone_is_marginal() {
    let base = q50("0.35", "基线", 6);
    let s8 = q50("0.35", "两端分层", 6);
    let s16 = q50("0.35", "两端分层K16", 6);
    println!("[contract] .35 基线 {base:.2}% / 分层K8 {s8:.2}% / 分层K16 {s16:.2}%");
    assert!(base - s16 < 0.2, "分层 K16 收益超过 0.2 点（{base:.2} → {s16:.2}）");
    assert!(s16 < base, "分层 K16 反而更差了");
}

/// 读 out/q51.csv：rough,feather,frames,err_pct,ratio_over_1f,inner_pct,edge_pct
fn q51(rg: &str, fth: &str, frames: &str, col: usize) -> f64 {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("out/q51.csv");
    let txt = std::fs::read_to_string(&path).expect("先跑 `depth-contract out q51` 生成 out/q51.csv");
    for line in txt.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        if f.len() == 7 && f[0] == rg && f[1] == fth && f[2] == frames {
            return f[col].trim().parse().unwrap_or(f64::NAN);
        }
    }
    f64::NAN
}

/// 契约 168：**带 1 px 羽化时，跨帧累积几乎换不来任何改善**（0.75% → 0.73%，只降 3%）。
/// 因为羽化把"方差"提前换成了"偏差"，而偏差不随帧数下降。
#[test]
fn temporal_accumulation_is_void_under_feathering() {
    let a = q51("0.10", "1.0", "1", 3);
    let b = q51("0.10", "1.0", "16", 3);
    println!("[contract] 羽化1 累积：1 帧 {a:.2}% → 16 帧 {b:.2}%");
    assert!(a - b < 0.1, "羽化下累积居然降了 {:.2} 点", a - b);
}

/// 契约 169：**关掉羽化，累积才真的生效**：.10 从 0.75% 降到 0.45%（0.60×），仍慢于 1/√N。
#[test]
fn accumulation_works_once_feathering_is_off() {
    let a = q51("0.10", "0.0", "1", 3);
    let b = q51("0.10", "0.0", "16", 3);
    println!("[contract] 无羽化累积：1 帧 {a:.2}% → 16 帧 {b:.2}%");
    assert!(b < a * 0.7, "无羽化 16 帧只到 {:.2}×", b / a);
    assert!(b > a * 0.25, "居然快过 1/√N（{:.2}×）—— 说明还有偏差", b / a);
}

/// 契约 170：**无羽化 + 16 帧，.20 进 1%**（0.91%）。
#[test]
fn sixteen_frames_without_feather_reach_one_percent() {
    let b = q51("0.20", "0.0", "16", 3);
    println!("[contract] .20 无羽化 16 帧 {b:.2}%");
    assert!(b < 1.0, ".20 没进 1%（{b:.2}%）");
}

/// 契约 171：**羽化的偏差落在内部像素上、且不随帧数变**：0.71% → 0.69%。
#[test]
fn feathering_biases_the_interior_and_it_sticks() {
    let a = q51("0.10", "1.0", "1", 5);
    let b = q51("0.10", "1.0", "16", 5);
    println!("[contract] 羽化1 内部：1 帧 {a:.2}% → 16 帧 {b:.2}%");
    assert!((a - b).abs() < 0.05, "内部误差动了 {:.2} 点", (a - b).abs());
}

/// 契约 172：**羽化的主要代价在边界**：.10 边界 1.17% → 关掉后 0.46%（降 0.7 点）。
#[test]
fn feathering_wrecks_the_boundary() {
    let on = q51("0.10", "1.0", "1", 6);
    let off = q51("0.10", "0.0", "1", 6);
    println!("[contract] .10 边界：羽化 1.0 {on:.2}% / 羽化 0 {off:.2}%");
    assert!(on - off > 0.5, "边界没差那么多（{on:.2} vs {off:.2}）");
}

/// 读 out/q52.csv：rough,mode,frames,err_pct,inner_pct,edge_pct
fn q52(rg: &str, mode: &str, frames: &str, col: usize) -> f64 {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("out/q52.csv");
    let txt = std::fs::read_to_string(&path).expect("先跑 `depth-contract out q52` 生成 out/q52.csv");
    for line in txt.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        if f.len() == 6 && f[0] == rg && f[1] == mode && f[2] == frames {
            return f[col].trim().parse().unwrap_or(f64::NAN);
        }
    }
    f64::NAN
}

/// 契约 173：**"只糊权重"在累积之后明显赢**：.10 的 8 帧 0.74% → 0.59%。
#[test]
fn blurring_only_the_weight_wins_after_accumulation() {
    let a = q52("0.10", "0", "8", 3);
    let b = q52("0.10", "1", "8", 3);
    println!("[contract] .10 8 帧：归一化卷积 {a:.2}% / 只糊权重 {b:.2}%");
    assert!(b < 0.65, "只糊权重没进 0.65%（{b:.2}%）");
    assert!(a - b > 0.1, "只糊权重没赢 0.1 点（{a:.2} vs {b:.2}）");
}

/// 契约 174：**"只糊权重"把边界偏差压掉了**：8 帧 .10 边界 1.20% → 0.49%。
#[test]
fn weight_only_blur_fixes_the_boundary() {
    let a = q52("0.10", "0", "8", 5);
    let b = q52("0.10", "1", "8", 5);
    println!("[contract] .10 8 帧边界：{a:.2}% → {b:.2}%");
    assert!(b < 0.6, "边界没进 0.6%（{b:.2}%）");
    assert!(a > 1.0, "对照臂边界居然没到 1%（{a:.2}%）");
}

/// 契约 175：**"只糊权重"单帧更差**（0.76% → 0.80%）：它把去噪的活全交给了时间累积。
#[test]
fn weight_only_blur_is_worse_on_a_single_frame() {
    let a = q52("0.10", "0", "1", 3);
    let b = q52("0.10", "1", "1", 3);
    println!("[contract] .10 单帧：归一化卷积 {a:.2}% / 只糊权重 {b:.2}%");
    assert!(b > a, "只糊权重单帧居然更好（{a:.2} vs {b:.2}）");
}

/// 契约 176：**先混后糊（masked blur）与现有写法等价**（.10 8 帧 0.74% vs 0.74%）。
/// 顺便记一笔：第一版没乘掩码，边界直接 29%，是把掩码外的 0 糊进来了。
#[test]
fn blurring_the_result_is_equivalent_to_the_current_formula() {
    let a = q52("0.10", "0", "8", 3);
    let c = q52("0.10", "2", "8", 3);
    println!("[contract] .10 8 帧：归一化卷积 {a:.2}% / 糊结果 {c:.2}%");
    assert!((a - c).abs() < 0.1, "两种写法不应当有这么大差别（{a:.2} vs {c:.2}）");
}

/// 契约 177：**"只糊权重"在 .20 上也赢**（8 帧 0.95% → 0.87%）。
#[test]
fn weight_only_blur_also_wins_at_mid_rough() {
    let a = q52("0.20", "0", "8", 3);
    let b = q52("0.20", "1", "8", 3);
    println!("[contract] .20 8 帧：{a:.2}% → {b:.2}%");
    assert!(b < 0.95, ".20 没进 0.95%（{b:.2}%）");
}

/// 读 out/q53.csv：rough,sigma,frames,err_pct,inner_pct,edge_pct
fn q53(rg: &str, sg: &str, frames: &str, col: usize) -> f64 {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("out/q53.csv");
    let txt = std::fs::read_to_string(&path).expect("先跑 `depth-contract out q53` 生成 out/q53.csv");
    for line in txt.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        if f.len() == 6 && f[0] == rg && f[1] == sg && f[2] == frames {
            return f[col].trim().parse().unwrap_or(f64::NAN);
        }
    }
    f64::NAN
}

/// 契约 178：**窄锥上 σ 越小越好**：.10 的 8 帧 σ=0.5 是 0.50%，σ=1 是 0.59%。
#[test]
fn narrow_cone_prefers_a_small_sigma() {
    let a = q53("0.10", "0.5", "8", 3);
    let b = q53("0.10", "1.0", "8", 3);
    println!("[contract] .10 8 帧：σ0.5 {a:.2}% / σ1.0 {b:.2}%");
    assert!(a < 0.55, "σ0.5 没进 0.55%（{a:.2}%）");
    assert!(a < b, "σ0.5 居然更差（{a:.2} vs {b:.2}）");
}

/// 契约 179：**"只糊权重"下 σ 越大越差**：.10 的 8 帧 σ=1/2/3 = 0.59/0.80/1.03%，单调变差。
/// 因为颜色不糊，加大 σ 只是在把 alpha 抹宽 —— 造出更宽的错权重环，却没有去噪收益。
#[test]
fn larger_sigma_monotonically_hurts_under_weight_only_blur() {
    let a = q53("0.10", "1.0", "8", 3);
    let b = q53("0.10", "2.0", "8", 3);
    let c = q53("0.10", "3.0", "8", 3);
    println!("[contract] .10 8 帧：σ1 {a:.2}% / σ2 {b:.2}% / σ3 {c:.2}%");
    assert!(b > a && c > b, "σ 加大没变差（{a:.2} / {b:.2} / {c:.2}）");
}

/// 契约 180：**中档反而要 σ=1**：.20 的 8 帧 σ0.5 是 0.90%、σ1.0 是 0.87%。
#[test]
fn mid_rough_likes_sigma_one() {
    let a = q53("0.20", "0.5", "8", 3);
    let b = q53("0.20", "1.0", "8", 3);
    println!("[contract] .20 8 帧：σ0.5 {a:.2}% / σ1.0 {b:.2}%");
    assert!(b < a, "σ1 没赢过 σ0.5（{a:.2} vs {b:.2}）");
}

/// 契约 181：**宽锥上 σ=1 与 σ=2 打平**（都是 1.82%）：到了这个宽度，再糊也没用。
#[test]
fn wide_cone_does_not_care_between_one_and_two() {
    let a = q53("0.35", "1.0", "8", 3);
    let b = q53("0.35", "2.0", "8", 3);
    println!("[contract] .35 8 帧：σ1 {a:.2}% / σ2 {b:.2}%");
    assert!((a - b).abs() < 0.1, "σ1/σ2 差得太多（{a:.2} vs {b:.2}）");
}

/// 契约 182：**分档只值 0.09 点**：最优（.10 σ0.5 / .20 σ1 / .35 σ1）比统一 σ=1 只省这一点。
/// 所以不值得为它多一个参数。
#[test]
fn per_roughness_sigma_is_not_worth_a_parameter() {
    let a = q53("0.10", "1.0", "8", 3);
    let b = q53("0.10", "0.5", "8", 3);
    println!("[contract] .10 分档收益 {:.2} 点", a - b);
    assert!(a - b < 0.15, "分档收益超过 0.15 点（{:.2}）", a - b);
}

/// 读 out/q54.csv：rough,frames,err_pct,inner_pct,edge_pct,ms
fn q54(rg: &str, frames: &str, col: usize) -> f64 {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("out/q54.csv");
    let txt = std::fs::read_to_string(&path).expect("先跑 `depth-contract out q54` 生成 out/q54.csv");
    for line in txt.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        if f.len() == 6 && f[0] == rg && f[1] == frames {
            return f[col].trim().parse().unwrap_or(f64::NAN);
        }
    }
    f64::NAN
}

/// 契约 183：**定稿配置只能有一个真源**：`MixParams::finalized()` 的每个字段都要是第 14–53 格
/// 定下来的那一档；任何一处被后来的实验改脏，这条会先红。
#[test]
fn finalized_config_is_pinned() {
    use depth_contract::hybrid::MixParams;
    let m = MixParams::finalized(0.35);
    assert_eq!(m.cone, 8, "锥射线条数不是 8（第 49 格定）");
    assert_eq!(m.truth_cone, 256, "真值条数不是 256（第 48/49 格定）");
    assert_eq!(m.feather_mode, 1, "羽化不是\"只糊权重\"（第 52 格定）");
    assert!((m.feather_px - 1.0).abs() < 1e-6, "σ 不是 1（第 53 格定）");
    assert_eq!(m.fb_n, 8, "兜底不是 8 方向（第 43 格定）");
    assert!((m.fb_switch - 0.15).abs() < 1e-6, "交接点不是 0.15（第 47 格定）");
    assert!(m.truth_fix && m.fb_fix, "入射语义没两端都开（第 46 格定）");
    assert!(m.reshade && m.full_shade, "命中不是整项重算（第 47 格定）");
    assert!(m.joint_w, "权重不是 albedo×rough 联合（第 28 格定）");
    println!("[contract] finalized(0.35) = cone{} tk{} feather_mode{} σ{} fb_n{}", m.cone, m.truth_cone, m.feather_mode, m.feather_px, m.fb_n);
}

/// 契约 184：**定稿配置在 .10 上 8 帧累积到 0.59%**，且与第 53 格 σ=1 那一档一致（±0.05）。
#[test]
fn finalized_config_reproduces_the_sigma_sweep() {
    let a = q54("0.10", "8", 2);
    let b = q53("0.10", "1.0", "8", 3);
    println!("[contract] .10 8 帧：定稿 {a:.2}% / q53 σ1 {b:.2}%");
    assert!(a < 0.65, "定稿没进 0.65%（{a:.2}%）");
    assert!((a - b).abs() < 0.05, "与 σ 扫描对不上（{a:.2} vs {b:.2}）");
}

/// 契约 185：**定稿在 .20 上 8 帧累积到 0.87%**。
#[test]
fn finalized_config_mid_rough() {
    let a = q54("0.20", "8", 2);
    println!("[contract] .20 8 帧 {a:.2}%");
    assert!(a < 0.95, ".20 没进 0.95%（{a:.2}%）");
}

/// 契约 186：**定稿在 .35 上 8 帧累积到 1.82%**（宽锥这一段剩下的是纯方差，羽化管不了）。
#[test]
fn finalized_config_wide_rough() {
    let a = q54("0.35", "8", 2);
    println!("[contract] .35 8 帧 {a:.2}%");
    assert!(a < 1.9, ".35 没进 1.9%（{a:.2}%）");
}

/// 契约 187：**三档上累积都必须是净收益**（单帧 → 8 帧严格下降）。
#[test]
fn accumulation_is_always_a_net_win() {
    for rg in ["0.10", "0.20", "0.35"] {
        let one = q54(rg, "1", 2);
        let eight = q54(rg, "8", 2);
        println!("[contract] .{rg} 单帧 {one:.2}% → 8 帧 {eight:.2}%");
        assert!(eight < one, ".{rg} 累积没带来改善（{one:.2} → {eight:.2}）");
    }
}

/// 契约 188：**三种口径的字节数是硬的**：落盘 20/29/44/65、.ply 56/92/152/236、
/// 显存 34/52/82/124。谁改了布局，先在这里红。
#[test]
fn splat_layout_is_pinned() {
    use depth_contract::budget::Layout;
    let want = [(20usize, 56usize, 34usize), (29, 92, 52), (44, 152, 82), (65, 236, 124)];
    for (deg, w) in want.iter().enumerate() {
        let l = Layout::new(deg as u8);
        assert_eq!(l.coeffs(), [1usize, 4, 9, 16][deg]);
        assert_eq!(l.packed(), w.0, "deg{deg} 落盘字节");
        assert_eq!(l.ply(), w.1, "deg{deg} ply 字节");
        assert_eq!(l.gpu(), w.2, "deg{deg} 显存字节");
    }
    println!("[contract] 落盘 20/29/44/65 B，压缩比 0.357/0.315/0.289/0.275");
}

/// 契约 189：**落盘文件的大小 = 头 + N × 每 splat 字节**（真文件，不是算式）。
#[test]
fn packed_file_matches_the_layout() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("out/q55_sh3.bin");
    let bytes = std::fs::read(&path).expect("先跑 `depth-contract out q55` 生成 out/q55_sh3.bin");
    let n = 65536usize;
    assert_eq!(&bytes[..5], b"VFSP1", "魔数不对");
    assert_eq!(bytes.len(), 16 + n * 65, "文件不是 16 + N*65");
    println!("[contract] q55_sh3.bin = {} B（{} B/splat 含头）", bytes.len(), bytes.len() / n);
}

/// 契约 190：**8 bit 量化不伤画**：位置 p95 < 0.1 mm、缩放 < 3%、旋转 < 2°、
/// α < 0.03、SH 相对 p95 < 1%、SH 绝对均值 / 平均辐亮度 < 0.6%。
#[test]
fn quantisation_is_below_visible() {
    use depth_contract::budget::{measure, street_cloud, Layout};
    let n = 16384usize; // 测试里跑小一号，比例不变
    let cloud = street_cloud(n, 0x5520, 3);
    let q = measure(&cloud, &Layout::new(3), 16);
    println!(
        "[contract] pos p95 {:.4} mm / scale {:.2}% / rot max {:.2}° / α {:.4} / SH p95 {:.2}% / |Δ| {:.4} vs {:.3}",
        q.pos_p95_mm, q.scale_max_rel_pct, q.rot_max_deg, q.alpha_max, q.sh_p95_rel_pct,
        q.sh_abs_mean, q.sh_mean_rad
    );
    assert!(q.pos_p95_mm < 0.1, "位置量化误差 {} mm 超了", q.pos_p95_mm);
    assert!(q.scale_max_rel_pct < 3.0, "缩放量化 {}% 超了", q.scale_max_rel_pct);
    assert!(q.rot_max_deg < 2.0, "旋转量化 {}° 超了（翻号那步是不是又丢了？）", q.rot_max_deg);
    assert!(q.alpha_max < 0.03, "α 量化 {} 超了", q.alpha_max);
    assert!(q.sh_p95_rel_pct < 1.0, "SH 相对 p95 {}% 超了", q.sh_p95_rel_pct);
    assert!(
        q.sh_abs_mean / q.sh_mean_rad.max(1e-6) < 0.006,
        "SH 绝对误差占比 {:.4} 超了 0.6%",
        q.sh_abs_mean / q.sh_mean_rad
    );
}

/// 契约 191：**一条 200 m 的街，4 M splat 在 1080p 上只吃 540 MB 显存**——路线 C 的
/// "300 m 内 <4 GB" 在纯 splat 存储这一层是达标的，难的是训练和 LOD，不是装不下。
#[test]
fn street_fits_in_vram() {
    use depth_contract::budget::{disk_mb, vram_mb, Layout};
    let l = Layout::new(3);
    let v4 = vram_mb(4_000_000, &l, 8160);
    let v20 = vram_mb(20_000_000, &l, 8160);
    let d4 = disk_mb(4_000_000, &l);
    println!("[contract] 4M splat SH3：显存 {v4:.0} MB / 落盘 {d4:.0} MB；20M：显存 {v20:.0} MB");
    assert!(v4 < 600.0, "4M 显存 {v4:.0} MB 超了");
    assert!(v20 < 3072.0, "20M 显存 {v20:.0} MB 超了 3 GB");
    assert!(d4 < 320.0, "4M 落盘 {d4:.0} MB 超了");
    // 20 M 的落盘也还得能塞进 8 GB 卡的显存之外（磁盘），这里只钉住量级
    assert!(disk_mb(20_000_000, &l) < 1300.0, "20M 落盘过了 1.3 GB");
}

/// 契约 192：**采集规模的自洽**：2 cm splat 半径 → 625 splat/m² → 5600 m² 的街 = 3.50 M；
/// 800 帧 4K 每帧摊 4375 个 splat。三个数只要变一个，这条就该有人看一眼。
#[test]
fn shoot_scale_is_self_consistent() {
    use depth_contract::budget::{splats_per_m2, street_area_m2};
    let area = street_area_m2(200.0, 6.0, 8.0);
    let dens = splats_per_m2(0.020);
    let n = area * dens;
    println!("[contract] 面积 {area:.0} m² × {dens:.0}/m² = {:.2} M splat；每帧 {:.0} 个", n / 1e6, n / 800.0);
    assert!((area - 5600.0).abs() < 1.0);
    assert!((dens - 625.0).abs() < 1.0);
    assert!((n / 1e6 - 3.5).abs() < 0.05);
    assert!((n / 800.0 - 4375.0).abs() < 20.0);
}

/// 契约 193：**视场角由画幅和焦距定死**：4096×3072 + 24 mm → 73.74° × 53.13°。
#[test]
fn lens_fov_is_exact() {
    use depth_contract::shoot::Cam;
    let c = Cam::new(4096, 3072, 24.0);
    let h = c.hfov().to_degrees();
    let v = c.vfov().to_degrees();
    println!("[contract] hfov {h:.3}° / vfov {v:.3}°");
    assert!((h - 73.740).abs() < 0.02, "水平视场 {h}");
    assert!((v - 53.130).abs() < 0.02, "垂直视场 {v}");
}

/// 契约 194：**9.5 m 处覆盖 14.25 × 9.50 m、287 px/m，2 cm splat 摊 132 px**
/// —— 分辨率富余 8 倍（判据只要 16 px），所以"拍不清"不是步长的约束。
#[test]
fn footprint_and_pixel_density() {
    use depth_contract::shoot::Cam;
    let c = Cam::new(4096, 3072, 24.0);
    let (w, h) = c.footprint(9.5);
    let ppm = c.px_per_m(9.5);
    let px = c.px_per_splat(9.5, 0.02);
    println!("[contract] footprint {w:.2}×{h:.2} m，{ppm:.1} px/m，splat {px:.0} px");
    assert!((w - 14.25).abs() < 0.05, "覆盖宽 {w}");
    assert!((h - 9.50).abs() < 0.05, "覆盖高 {h}");
    assert!((ppm - 287.4).abs() < 1.0, "px/m {ppm}");
    assert!((px - 132.0).abs() < 3.0, "splat 像素 {px}");
}

/// 契约 195：**重叠率不是瓶颈，视数才是**：3 m 步长还有 78.9% 重叠，
/// 但只有 4.75 视；6 视要求步长 ≤ 2.38 m。
#[test]
fn overlap_is_not_the_bottleneck() {
    use depth_contract::shoot::{frames_for, overlap, views_per_point};
    let fp = 14.25f32;
    let ov3 = overlap(3.0, fp);
    let v3 = views_per_point(3.0, fp);
    let v23 = views_per_point(2.38, fp);
    let fr = frames_for(200.0, 2.38);
    println!("[contract] 3 m：重叠 {:.1}%、视数 {v3:.2}；2.38 m：视数 {v23:.2}、{fr} 帧", ov3 * 100.0);
    assert!(ov3 > 0.78, "3 m 重叠只有 {:.1}%", ov3 * 100.0);
    assert!(v3 < 5.0, "3 m 视数 {v3:.2} 不该 ≥5");
    assert!(v23 >= 5.9, "2.38 m 视数 {v23:.2} 不够 6");
    assert_eq!(fr, 86, "200 m / 2.38 m 的帧数");
}

/// 契约 196：**平视拍丢 1.65 m 墙顶**；抬 10° 就够（对准墙心要 14.18°）。
#[test]
fn level_camera_loses_the_wall_top() {
    use depth_contract::shoot::{blind_top_at_level, cover_top, pitch_for_wall, Cam};
    let c = Cam::new(4096, 3072, 24.0);
    let blind = blind_top_at_level(&c, 1.6, 8.0, 9.5);
    let p10 = cover_top(&c, 1.6, 9.5, 10.0);
    let p0 = cover_top(&c, 1.6, 9.5, 0.0);
    let need = pitch_for_wall(1.6, 8.0, 9.5);
    println!("[contract] 平视盲顶 {blind:.2} m；pitch0 到 {p0:.2} m；pitch10 到 {p10:.2} m；对准墙心 {need:.2}°");
    assert!((blind - 1.65).abs() < 0.03, "盲顶 {blind}");
    assert!(p0 < 6.4, "平视画面上沿 {p0}");
    assert!(p10 > 8.0, "10° 只到 {p10}");
    assert!((need - 14.18).abs() < 0.2, "对准墙心 {need}°");
}

/// 契约 197：**基线与深度误差成反比**：0.5 m 步长 σz 66 mm，2.3 m 步长 14 mm；
/// 两条判据（视数 ≥6、σz ≤ 2 cm）在 2.3–2.4 m 交汇。
#[test]
fn baseline_trades_against_depth() {
    use depth_contract::shoot::{depth_err_m, f_px, Cam};
    let c = Cam::new(4096, 3072, 24.0);
    let f = f_px(&c);
    let e05 = depth_err_m(9.5, f, 0.5, 1.0) * 1000.0;
    let e23 = depth_err_m(9.5, f, 2.3, 1.0) * 1000.0;
    println!("[contract] f_px {f:.0}；0.5 m → {e05:.1} mm，2.3 m → {e23:.1} mm");
    assert!((e05 - 66.1).abs() < 1.0, "0.5 m 的 σz {e05}");
    assert!((e23 - 14.4).abs() < 0.5, "2.3 m 的 σz {e23}");
    assert!(e23 < 20.0, "2.3 m 的 σz 还超 2 cm（splat 半径）");
}

/// 契约 198：**遮挡与拖影**：停 1.5 m 高的车挡掉墙根 1.49 m（每车 6.7 m²）；
/// 1.2 m/s 走拍 1/500 s 只有 0.69 px 拖影，1/60 s 是 5.75 px。
#[test]
fn shadows_and_motion_blur() {
    use depth_contract::shoot::{blur_px, car_shadow_h};
    let sh = car_shadow_h(1.6, 1.5, 9.5, 1.0);
    let b500 = blur_px(1.2, 1.0 / 500.0, 287.4);
    let b60 = blur_px(1.2, 1.0 / 60.0, 287.4);
    println!("[contract] 车影高 {sh:.2} m（每车 {:.1} m²）；拖影 1/500 = {b500:.2} px，1/60 = {b60:.2} px", sh * 4.5);
    assert!((sh - 1.49).abs() < 0.03, "车影高 {sh}");
    assert!((b500 - 0.69).abs() < 0.02, "1/500 拖影 {b500}");
    assert!((b60 - 5.75).abs() < 0.1, "1/60 拖影 {b60}");
}

/// 契约 199：**pack → unpack 是闭环**：点数、阶数、位置都对得上
/// （位置 p95 < 0.05 mm，就是 24-bit 定点在 ±512 m 上的半步）。
#[test]
fn pack_unpack_round_trips() {
    use depth_contract::budget::{pack, unpack, wall_cloud, Layout};
    let c = wall_cloud(4096, 0x57, 3);
    let l = Layout::new(3);
    let bytes = pack(&c, &l);
    let u = unpack(&bytes, &l).expect("解包失败");
    assert_eq!(u.len(), c.len());
    assert_eq!(u.sh_deg, 3);
    let mut d: Vec<f32> = Vec::new();
    for (a, b) in c.pos.iter().zip(u.pos.iter()) {
        let e = (0..3)
            .map(|k| (a[k] - b[k]).abs() * 1000.0)
            .fold(0.0f32, f32::max);
        d.push(e);
    }
    d.sort_by(|x, y| x.partial_cmp(y).unwrap());
    let p95 = d[(d.len() - 1) * 19 / 20];
    println!("[contract] 解包 {} 点，位置 p95 {p95:.4} mm", u.len());
    assert!(p95 < 0.05, "位置 p95 {p95} mm");
}

/// 契约 200：**8 bit 的包画出来和 f32 分不出**：PSNR > 50 dB。
#[test]
fn quantised_cloud_renders_without_visible_loss() {
    use depth_contract::budget::{pack, unpack, wall_cloud, Layout};
    use depth_contract::math::Vec3;
    use depth_contract::splat::{psnr, render, View};
    let c = wall_cloud(4096, 0x57, 3);
    let l = Layout::new(3);
    let u = unpack(&pack(&c, &l), &l).unwrap();
    let v = View::new(320, 240, Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 0.0), 60.0);
    let a = render(&c, &v, 2);
    let b = render(&u, &v, 2);
    let (p, maxd, mae) = psnr(&a, &b, 0.02);
    println!("[contract] 8 bit vs f32：PSNR {p:.2} dB，max {maxd:.4}，mae {mae:.4}");
    assert!(p > 50.0, "PSNR 只有 {p:.2} dB");
    assert!(maxd < 0.05, "最大通道差 {maxd}");
}

/// 契约 201：**SH 阶数是单调的**：只用 l≤0 < 只用 l≤1 < 全开 l≤2
/// （这个点云的 l=2 系数很小，所以差距是"数字可见、肉眼不必"）。
#[test]
fn sh_band_ablation_is_monotone() {
    use depth_contract::budget::wall_cloud;
    use depth_contract::math::Vec3;
    use depth_contract::splat::{psnr, render, View};
    let c = wall_cloud(4096, 0x57, 3);
    let v = View::new(320, 240, Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 0.0), 60.0);
    let full = render(&c, &v, 2);
    let b0 = psnr(&full, &render(&c, &v, 0), 0.02).0;
    let b1 = psnr(&full, &render(&c, &v, 1), 0.02).0;
    println!("[contract] l≤0 {b0:.2} dB / l≤1 {b1:.2} dB");
    assert!(b0 < b1, "l≤0 ({b0:.2}) 竟然不比 l≤1 ({b1:.2}) 差");
    assert!(b1 < 60.0, "l≤1 已经 {b1:.2} dB —— 那这个点云没有阶数依赖");
}

/// 契约 202：**光栅器是确定的**：同一输入两次渲染逐字节相同。
#[test]
fn rasteriser_is_deterministic() {
    use depth_contract::budget::wall_cloud;
    use depth_contract::math::Vec3;
    use depth_contract::splat::{render, View};
    let c = wall_cloud(2048, 0x57, 3);
    let v = View::new(200, 150, Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 0.0), 60.0);
    let a = render(&c, &v, 2);
    let b = render(&c, &v, 2);
    assert_eq!(a.rgb, b.rgb);
    assert_eq!(a.cov, b.cov);
    println!("[contract] 两次渲染一致，{} 个 splat 进光栅", a.n);
}

/// 契约 203：**覆盖率自洽**：每像素 cov ∈ [0,1]，中心区域接近 1。
#[test]
fn coverage_is_well_formed() {
    use depth_contract::budget::wall_cloud;
    use depth_contract::math::Vec3;
    use depth_contract::splat::{render, View};
    let c = wall_cloud(8192, 0x57, 3);
    let v = View::new(320, 240, Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 0.0), 60.0);
    let r = render(&c, &v, 2);
    let mut mn = 1.0f32;
    let mut mx = 0.0f32;
    let mut over = 0usize;
    for &c in &r.cov {
        mn = mn.min(c);
        mx = mx.max(c);
        if c > 0.9 {
            over += 1;
        }
    }
    let mean: f32 = r.cov.iter().sum::<f32>() / r.cov.len() as f32;
    println!(
        "[contract] cov ∈ [{mn:.3}, {mx:.3}]，均值 {mean:.3}，≥0.9 的像素 {over} / {}",
        r.cov.len()
    );
    assert!(mn >= 0.0 && mx <= 1.0001, "cov 越界 [{mn}, {mx}]");
    assert!(mx > 0.95, "最不透明的像素只有 {mx}");
    // 不要求"大部分像素接近实心"：这是**点云**不是三角面，墙面是 16 万个
    // 带 α 的高斯堆出来的，边缘与缝隙本来就半透。只要求整体不空。
    assert!(mean > 0.30, "整幅平均覆盖只有 {mean:.3}");
}

/// 契约 204：**EWA 投一个球，半径必须等于 f·s/z**（投影本身的自检）。
/// 做法：一颗各向同性 splat 摆在 z=2，量图像的覆盖率二阶矩。
#[test]
fn ewa_of_a_sphere_has_analytic_radius() {
    use depth_contract::budget::Cloud;
    use depth_contract::math::Vec3;
    use depth_contract::splat::{render_ewa, View};
    let c = Cloud {
        pos: vec![[0.0, 0.0, 2.0]],
        scale: vec![[0.05, 0.05, 0.05]],
        rot: vec![[0.0, 0.0, 0.0, 1.0]],
        alpha: vec![1.0],
        sh: vec![[0.0; 48]],
        sh_deg: 0,
    };
    let v = View::new(200, 200, Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 0.0), 60.0);
    let r = render_ewa(&c, &v, 0, true);
    // 期望 σ = f_px · s / z
    let fpy = 0.5 * 200.0 / (60.0f32.to_radians() * 0.5).tan();
    let want = fpy * 0.05 / 2.0;
    // 覆盖率加权二阶矩（x 方向）
    let (mut num, mut den) = (0.0f64, 0.0f64);
    for (i, &cv) in r.cov.iter().enumerate() {
        let x = (i % 200) as f64 - 100.0;
        let w = cv as f64;
        num += w * x * x;
        den += w;
    }
    let got = (num / den).sqrt() as f32;
    println!("[contract] EWA 球 σ 实测 {got:.3} px / 解析 {want:.3} px");
    assert!((got - want).abs() / want < 0.06, "σ {got} vs {want}");
}

/// 契约 205：**剔除是无损的**（丢掉的那些本来就不落像素）。
#[test]
fn ewa_cull_is_lossless() {
    use depth_contract::math::Vec3;
    use depth_contract::splat::{psnr, render_ewa, wall_cloud_hi, View};
    let c = wall_cloud_hi(4096, 0x58c1);
    let v = View::new(320, 240, Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 0.0), 60.0);
    let a = render_ewa(&c, &v, 2, false);
    let b = render_ewa(&c, &v, 2, true);
    let (p, mx, _) = psnr(&a, &b, 0.02);
    println!("[contract] 剔除前后 PSNR {p:.2} dB（丢 {} 颗）", a.n - b.n);
    assert!(p > 60.0, "剔除改了画面：{p:.2} dB");
}

/// 契约 206：**真 EWA 比"各向同性(max 轴)"更接近超采样参照**。
#[test]
fn ewa_beats_isotropic_against_supersampled_ref() {
    use depth_contract::budget::Cloud;
    use depth_contract::math::Vec3;
    use depth_contract::splat::{box_down, psnr, render, render_ewa, wall_cloud_hi, View};
    // 密度要够：4096 点 / 320×240 时"洞"比"形状"更主导，排序会翻（已实测 25.81 vs 25.11）。
    // 这条契约钉的是"同一份点云、够密的采样下，EWA 的音量更高"。
    let c = wall_cloud_hi(16384, 0x58c2);
    let v = View::new(640, 480, Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 0.0), 60.0);
    let big = View::new(2560, 1920, v.eye, v.fwd, v.up, v.fov_y_deg);
    let hi = render_ewa(&c, &big, 2, true);
    let reference = box_down(&hi, 2560, 1920, 4);
    // 公平的对照：半径取最大轴
    let mut cmax = Cloud {
        pos: c.pos.clone(),
        scale: c.scale.clone(),
        rot: c.rot.clone(),
        alpha: c.alpha.clone(),
        sh: c.sh.clone(),
        sh_deg: c.sh_deg,
    };
    for s in cmax.scale.iter_mut() {
        let m = s[0].max(s[1]).max(s[2]);
        *s = [m, m, m];
    }
    let iso = render(&cmax, &v, 2);
    let ewa = render_ewa(&c, &v, 2, true);
    let p_iso = psnr(&iso, &reference, 0.02).0;
    let p_ewa = psnr(&ewa, &reference, 0.02).0;
    println!("[contract] vs 4× 参照：各向同性(max) {p_iso:.2} dB / 真 EWA {p_ewa:.2} dB");
    assert!(p_ewa > p_iso + 0.5, "EWA {p_ewa:.2} 没赢过 iso {p_iso:.2}");
}

/// 契约 207：**l=3 的细节是真的、而且很弱**（用 dB 说话，别用形容词）。
#[test]
fn third_band_adds_only_a_little() {
    use depth_contract::math::Vec3;
    use depth_contract::splat::{psnr, render_ewa, wall_cloud_hi, View};
    let c = wall_cloud_hi(4096, 0x58c3);
    let v = View::new(320, 240, Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 0.0), 60.0);
    let full = render_ewa(&c, &v, 3, true);
    let p1 = psnr(&full, &render_ewa(&c, &v, 1, true), 0.02).0;
    let p2 = psnr(&full, &render_ewa(&c, &v, 2, true), 0.02).0;
    println!("[contract] vs l≤3：l≤1 {p1:.2} dB / l≤2 {p2:.2} dB");
    assert!(p1 < p2, "l≤2 ({p2:.2}) 竟然不如 l≤1 ({p1:.2})");
    assert!(p2 > 45.0, "l=3 那 7 个基值超过 5 dB —— 判断要改");
}

/// 契约 208：**EWA 也是确定的**（同一输入两次逐字节相同）。
#[test]
fn ewa_is_deterministic() {
    use depth_contract::math::Vec3;
    use depth_contract::splat::{render_ewa, wall_cloud_hi, View};
    let c = wall_cloud_hi(2048, 0x58c4);
    let v = View::new(200, 150, Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 0.0), 60.0);
    let a = render_ewa(&c, &v, 3, true);
    let b = render_ewa(&c, &v, 3, true);
    assert_eq!(a.rgb, b.rgb);
    assert_eq!(a.cov, b.cov);
    println!("[contract] EWA 两次一致，{} 颗进光栅", a.n);
}

/// 契约 209：**dc 的解析梯度要对得上有限差**（这是"可微"两个字的底线）。
#[test]
fn dc_gradient_matches_finite_difference() {
    use depth_contract::budget::Cloud;
    use depth_contract::math::Vec3;
    use depth_contract::splat::{Render, View};
    use depth_contract::train::Train;
    let mut c = Cloud {
        pos: vec![[-1.0, 0.5, 9.0]],
        scale: vec![[0.14, 0.14, 0.06]],
        rot: vec![[0.0, 0.0, 0.0, 1.0]],
        alpha: vec![0.6],
        sh: vec![[0.0; 48]],
        sh_deg: 0,
    };
    for ch in 0..3 {
        c.sh[0][ch * 16] = [0.4f32, -0.2, 0.1][ch] / 0.282_094_8;
    }
    let v = View::new(160, 120, Vec3::new(-1.0, 0.5, 0.0), Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 0.0), 60.0);
    let mut target = Render {
        rgb: vec![0.23f32; 160 * 120 * 3],
        cov: vec![1.0; 160 * 120],
        n: 1,
        rad_mean: 1.0,
        bbox: (0.0, 0.0, 0.0, 0.0),
    };
    for i in 0..target.rgb.len() {
        target.rgb[i] = 0.18 + 0.02 * (i % 7) as f32;
    }
    let mut tr = Train::new(c);
    let npix = 160.0f32 * 120.0f32;
    let g = tr.grad_only(&v, &target);
    let base = tr.theta.clone();
    let idx = tr.n * 4; // 第 0 颗的 dc.r
    let eps = 1e-3f32;
    // analytic（代码里的 g 没除 npix·3）
    let analytic = g[idx] / (npix * 3.0);
    let mut l_plus = 0.0f32;
    let mut l_minus = 0.0f32;
    tr.theta = base.clone();
    tr.theta[idx] += eps;
    l_plus = tr.loss(&v, &target);
    tr.theta = base.clone();
    tr.theta[idx] -= eps;
    l_minus = tr.loss(&v, &target);
    tr.theta = base;
    let numeric = (l_plus - l_minus) / (2.0 * eps);
    println!("[contract] dc 梯度 解析 {analytic:.5} / 有限差 {numeric:.5}");
    assert!((analytic - numeric).abs() < 0.02 * analytic.abs().max(1e-4).max(numeric.abs().max(1e-4)) + 2e-3,
        "解析 {analytic} vs 有限差 {numeric}");
}

/// 契约 210：**alpha(logit) 的解析梯度也要对**。
#[test]
fn alpha_gradient_matches_finite_difference() {
    use depth_contract::budget::Cloud;
    use depth_contract::math::Vec3;
    use depth_contract::splat::{Render, View};
    use depth_contract::train::Train;
    let c = Cloud {
        pos: vec![[-1.0, 0.5, 9.0]],
        scale: vec![[0.14, 0.14, 0.06]],
        rot: vec![[0.0, 0.0, 0.0, 1.0]],
        alpha: vec![0.6],
        sh: vec![[0.0; 48]],
        sh_deg: 0,
    };
    let v = View::new(160, 120, Vec3::new(-1.0, 0.5, 0.0), Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 0.0), 60.0);
    let mut target = Render {
        rgb: vec![0.23f32; 160 * 120 * 3],
        cov: vec![1.0; 160 * 120],
        n: 1,
        rad_mean: 1.0,
        bbox: (0.0, 0.0, 0.0, 0.0),
    };
    for i in 0..target.rgb.len() {
        target.rgb[i] = 0.30 + 0.02 * (i % 5) as f32;
    }
    let mut tr = Train::new(c);
    let npix = 160.0f32 * 120.0f32;
    let g = tr.grad_only(&v, &target);
    let base = tr.theta.clone();
    let idx = tr.n * 3;
    let eps = 1e-3f32;
    let analytic = g[idx] / (npix * 3.0);
    tr.theta = base.clone();
    tr.theta[idx] += eps;
    let l_plus = tr.loss(&v, &target);
    tr.theta = base.clone();
    tr.theta[idx] -= eps;
    let l_minus = tr.loss(&v, &target);
    tr.theta = base;
    let numeric = (l_plus - l_minus) / (2.0 * eps);
    println!("[contract] alpha 梯度 解析 {analytic:.5} / 有限差 {numeric:.5}");
    assert!((analytic - numeric).abs() < 0.02 * analytic.abs().max(numeric.abs()).max(1e-4) + 2e-3,
        "解析 {analytic} vs 有限差 {numeric}");
}

/// 契约 211：**训练用的前向与出图用的 `render_ewa` 是同一套投影**（图要对得上）。
#[test]
fn train_forward_matches_render_ewa() {
    use depth_contract::math::Vec3;
    use depth_contract::splat::{render_ewa, wall_cloud_hi, View};
    use depth_contract::train::Train;
    let c = wall_cloud_hi(2048, 0x59c1);
    let v = View::new(200, 150, Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 0.0), 60.0);
    let mut tr = Train::new(c.clone());
    let a = tr.render(&v);
    let b = render_ewa(&c, &v, 0, true);
    let mut maxd = 0.0f32;
    let mut at = 0usize;
    let mut ndiff = 0usize;
    for i in 0..a.rgb.len() {
        let d = (a.rgb[i] - b.rgb[i]).abs();
        if d > 1e-3 {
            ndiff += 1;
        }
        if d > maxd {
            maxd = d;
            at = i;
        }
    }
    let pix = at / 3;
    println!(
        "[contract] 训练前向 vs render_ewa：最大像素差 {maxd:.6} @ pix({},{}) n={}/{} cov={:.4}/{:.4} >1e-3 的通道 {ndiff}",
        pix % 200, pix / 200, a.n, b.n, a.cov[pix], b.cov[pix]
    );
    assert!(maxd < 3e-3, "两套投影不一致：{maxd}");
}

/// 契约 212：**训练是确定的**（同初始化、同视图序列，50 步后参数逐位相同）。
#[test]
fn training_is_deterministic() {
    use depth_contract::math::Vec3;
    use depth_contract::splat::{render_ewa, wall_cloud_hi, View};
    use depth_contract::train::Train;
    let c = wall_cloud_hi(512, 0x59c2);
    let v = View::new(120, 90, Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 0.0), 60.0);
    let tgt = render_ewa(&c, &v, 0, true);
    let mut a = Train::new(c.clone());
    let mut b = Train::new(c);
    for _ in 0..50 {
        a.step(&v, &tgt);
        b.step(&v, &tgt);
    }
    assert_eq!(a.theta, b.theta, "两次训练参数不同");
    println!("[contract] 50 步训练两次逐位一致，L1 终值 {:.4}", a.last_l1);
}

/// 契约 213：**训练确实在降 loss**（100 步至少降 20%）。
#[test]
fn training_reduces_loss() {
    use depth_contract::math::Vec3;
    use depth_contract::splat::{render_ewa, wall_cloud_hi, View};
    use depth_contract::train::Train;
    // 真值：贴在 z≈9 平面上的墙（z 加 1 mm 坡度，避免同深度下合成次序未定义）
    let mut gt = wall_cloud_hi(1024, 0x59c3);
    for s in gt.scale.iter_mut() {
        *s = [0.14, 0.14, 0.06];
    }
    for i in 0..gt.len() {
        gt.pos[i][2] = 9.0 + 0.001 * (i as f32) / (gt.len() as f32);
    }
    let v = View::new(160, 120, Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 0.0), 60.0);
    // 目标图来自真值；训练从"打散在墙前的同一批 splat"出发，所以 l0 不是 0
    let tgt = render_ewa(&gt, &v, 0, true);
    let mut c = gt.clone();
    let mut rng = depth_contract::gi::Rng(0x59c4);
    for i in 0..c.len() {
        c.pos[i] = [-6.0 + 12.0 * rng.next(), -4.0 + 8.0 * rng.next(), 8.4 + 1.2 * rng.next()];
        c.alpha[i] = 0.5;
        for k in 0..48 {
            c.sh[i][k] = 0.0;
        }
    }
    let mut tr = Train::new(c);
    let l0 = tr.loss(&v, &tgt);
    for _ in 0..100 {
        tr.step(&v, &tgt);
    }
    let l1 = tr.loss(&v, &tgt);
    println!("[contract] 100 步：L1 {l0:.4} → {l1:.4}（{:+.1}%）", (l1 / l0 - 1.0) * 100.0);
    assert!(l1 < l0 * 0.8, "没降够：{l0} → {l1}");
}

// ───────────────── 第 60 格：EWA 的 z 轴项 + 协方差参数化 ─────────────────

#[test]
fn ewa_conic_includes_depth_axis() {
    use depth_contract::math::Vec3;
    use depth_contract::splat::{cov3_pub, ewa_conic_pub, wall_cloud_hi, View};
    let mut c = wall_cloud_hi(64, 0x60a1);
    for s in c.scale.iter_mut() {
        *s = [0.14, 0.14, 0.06];
    }
    let eye = Vec3::new(-4.0, -0.3, 1.0);
    let fwd = (Vec3::new(-2.2, -0.105, 9.0) - eye).normalize();
    let v = View::new(160, 120, eye, fwd, Vec3::new(0.0, 1.0, 0.0), 60.0);
    let f = v.fwd.normalize();
    let mut r = f.cross(v.up).normalize();
    if r.length() < 1e-3 {
        r = f.cross(Vec3::new(1.0, 0.0, 0.0)).normalize();
    }
    let u = r.cross(f);
    let fpx = 0.5 * v.h as f32 / (v.fov_y_deg.to_radians() * 0.5).tan();
    let i = 3usize;
    let d = Vec3::new(c.pos[i][0], c.pos[i][1], c.pos[i][2]) - v.eye;
    let (x, y, z) = (d.dot(r), d.dot(u), d.dot(f));
    let jac: [[f32; 3]; 2] = [
        [fpx / z, 0.0, -fpx * x / (z * z)],
        [0.0, -fpx / z, fpx * y / (z * z)],
    ];
    let cap = 0.25 * ((v.w * v.w + v.h * v.h) as f32);
    let (conic, _rad, _cp) = ewa_conic_pub(
        &c, i, [r.x, r.y, r.z], [u.x, u.y, u.z], [f.x, f.y, f.z], jac, 0.3, cap,
    );
    // 独立参照：A = (J·B) Σ (J·B)ᵀ + 0.3 I，取逆
    let bb = [[r.x, r.y, r.z], [u.x, u.y, u.z], [f.x, f.y, f.z]];
    let mut jb = [[0.0f32; 3]; 2];
    for p in 0..2 {
        for a in 0..3 {
            jb[p][a] = jac[p][0] * bb[0][a] + jac[p][1] * bb[1][a] + jac[p][2] * bb[2][a];
        }
    }
    let s = cov3_pub(&c, i);
    let qf = |a: &[f32; 3], b: &[f32; 3]| -> f32 {
        let mut acc = 0.0f32;
        for i in 0..3 {
            for j in 0..3 {
                acc += a[i] * s[i][j] * b[j];
            }
        }
        acc
    };
    let p0 = qf(&jb[0], &jb[0]) + 0.3;
    let q0 = qf(&jb[0], &jb[1]);
    let r0 = qf(&jb[1], &jb[1]) + 0.3;
    let det = p0 * r0 - q0 * q0;
    let refc = [r0 / det, -q0 / det, p0 / det];
    let mut mx = 0.0f32;
    for k in 0..3 {
        mx = mx.max((conic[k] - refc[k]).abs());
    }
    println!("[contract] conic 全式 vs 独立参照：最大差 {mx:.6}（conic {:?}）", conic);
    assert!(mx < 1e-5, "conic 少算了相机 z 轴项：{conic:?} vs {refc:?}");
    // 只填两行的旧式必须明显不同（回归锁：谁把它改回去，这条就红）
    let mut s2old = [[0.0f32; 3]; 3];
    for p in 0..3 {
        for q in 0..3 {
            let mut acc = 0.0f32;
            for a in 0..3 {
                for b in 0..3 {
                    acc += bb[p][a] * bb[q][b] * s[a][b];
                }
            }
            if p < 2 {
                s2old[p][q] = acc;
            }
        }
    }
    let mut t2 = [[0.0f32; 2]; 2];
    for p in 0..2 {
        for q in 0..2 {
            let mut acc = 0.0f32;
            for a in 0..3 {
                for b in 0..3 {
                    acc += jac[p][a] * jac[q][b] * s2old[a][b];
                }
            }
            t2[p][q] = acc;
        }
    }
    let (po, qo, ro) = (t2[0][0] + 0.3, t2[0][1], t2[1][1] + 0.3);
    let d2 = po * ro - qo * qo;
    let oldc = [ro / d2, -qo / d2, po / d2];
    let rel = (0..3)
        .map(|k| (oldc[k] - refc[k]).abs() / refc[k].abs().max(1.0))
        .fold(0.0f32, f32::max);
    println!("[contract] 旧式（只填两行）相对差 {rel:.4}");
    assert!(rel > 0.01, "旧式居然和全式一样，说明这条锁没意义");
}

#[test]
fn cov_grad_matches_finite_difference() {
    use depth_contract::budget::Cloud;
    use depth_contract::math::Vec3;
    use depth_contract::splat::{render_ewa, View};
    use depth_contract::train::Train;
    let v = View::new(
        64,
        64,
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(0.0, 0.0, 1.0),
        Vec3::new(0.0, 1.0, 0.0),
        60.0,
    );
    let cloud = Cloud {
        pos: vec![[0.0, 0.0, 3.0]],
        scale: vec![[0.4, 0.22, 0.1]],
        rot: vec![[0.0, 0.0, 0.0, 1.0]],
        alpha: vec![0.9],
        sh: vec![[0.0; 48]],
        sh_deg: 0,
    };
    let mut tc = cloud.clone();
    for ch in [0usize, 16, 32] {
        tc.sh[0][ch] = 0.6 / 0.282_094_8;
    }
    let tgt = render_ewa(&tc, &v, 0, true);
    let mut tr = Train::new_free_cov(cloud.clone());
    let g = tr.grad_only(&v, &tgt)[7];
    let base = tr.loss(&v, &tgt);
    let eps = 1e-4f32;
    let mut t2 = Train::new_free_cov(cloud);
    t2.theta[7] += eps;
    t2.sync();
    let fd = (t2.loss(&v, &tgt) - base) / eps;
    let ratio = g / (v.w * v.h) as f32 / fd;
    println!("[contract] ∂L/∂sxx：解析(mean) {:.5} 有限差 {fd:.5} 比值 {ratio:.4}", g / (v.w * v.h) as f32);
    assert!((ratio - 1.0).abs() < 0.15, "Σ 梯度不对：{ratio}");
}

#[test]
fn cov_forward_matches_render_ewa() {
    use depth_contract::math::Vec3;
    use depth_contract::splat::{render_ewa, wall_cloud_hi, View};
    use depth_contract::train::Train;
    let mut c = wall_cloud_hi(512, 0x60a2);
    for s in c.scale.iter_mut() {
        *s = [0.14, 0.14, 0.06];
    }
    let v = View::new(
        160,
        120,
        Vec3::new(-4.0, -0.3, 1.0),
        Vec3::new(-2.2, -0.105, 9.0).normalize(),
        Vec3::new(0.0, 1.0, 0.0),
        60.0,
    );
    let a = Train::new_free_cov(c.clone()).render(&v);
    let b = render_ewa(&c, &v, 0, true);
    let mut mx = 0.0f32;
    let mut nd = 0;
    for i in 0..a.rgb.len() {
        let d = (a.rgb[i] - b.rgb[i]).abs();
        mx = mx.max(d);
        if d > 1e-3 {
            nd += 1;
        }
    }
    println!("[contract] 协方差模式前向 vs render_ewa：最大 {mx:.6}，>1e-3 的通道 {nd}");
    assert!(mx < 1e-3, "协方差模式前向和 render_ewa 不是同一条式子：{mx}");
}

#[test]
fn cov_only_training_reduces_loss() {
    use depth_contract::budget::Cloud;
    use depth_contract::math::Vec3;
    use depth_contract::splat::{render_ewa, View};
    use depth_contract::train::Train;
    let v = View::new(
        64,
        64,
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(0.0, 0.0, 1.0),
        Vec3::new(0.0, 1.0, 0.0),
        60.0,
    );
    let cloud = Cloud {
        pos: vec![[0.0, 0.0, 3.0]],
        scale: vec![[0.4, 0.22, 0.1]],
        rot: vec![[0.0, 0.0, 0.0, 1.0]],
        alpha: vec![0.9],
        sh: vec![[0.0; 48]],
        sh_deg: 0,
    };
    let mut tc = cloud.clone();
    for ch in [0usize, 16, 32] {
        tc.sh[0][ch] = 0.6 / 0.282_094_8;
    }
    let tgt = render_ewa(&tc, &v, 0, true);
    let mut tr = Train::new_free_cov(cloud);
    tr.lr_cov = 2e-3;
    tr.lr_pos = 0.0;
    tr.lr_alpha = 0.0;
    tr.lr_dc = 0.0;
    let l0 = tr.loss(&v, &tgt);
    for _ in 0..30 {
        tr.step(&v, &tgt);
    }
    let l1 = tr.loss(&v, &tgt);
    println!("[contract] 只训 Σ 30 步：L1 {l0:.5} → {l1:.5}（{:+.1}%）", (l1 / l0 - 1.0) * 100.0);
    assert!(l1 < l0 * 0.95, "只训 Σ 都不降：{l0} → {l1}");
}

// ───────────────── 第 61 格：densify / prune ─────────────────

#[test]
fn split_halves_each_selected_splat() {
    use depth_contract::splat::{cov3_pub, wall_cloud_hi};
    use depth_contract::train::split_selected;
    let c = wall_cloud_hi(256, 0x61a1);
    let sel: Vec<usize> = (0..256).filter(|i| i % 4 == 0).collect();
    let o = split_selected(&c, &sel);
    assert_eq!(o.len(), 256 + sel.len());
    let tr = |x: &[[f32; 3]; 3]| x[0][0] + x[1][1] + x[2][2];
    let before: f32 = (0..256).map(|i| tr(&cov3_pub(&c, i))).sum();
    let after: f32 = (0..o.len()).map(|i| tr(&cov3_pub(&o, i))).sum();
    // 每颗拆成 0.7× 的两个子：0.49×2 = 0.98，只有被选中的那部分会降
    let frac = sel.len() as f32 / 256.0;
    let expect = 1.0 - 0.02 * frac;
    let ratio = after / before;
    println!("[contract] split 后 Σ trace 总量比 {ratio:.4}（期望 {expect:.4}）");
    assert!((ratio - expect).abs() < 0.005, "分裂没有按 0.7 缩放：{ratio} vs {expect}");
    // 每个输出都能对上一个父：scale 相同或 0.7×，sh/alpha/rot 一致
    let mut ok = 0usize;
    for i in 0..o.len() {
        let mut hit = false;
        for j in 0..256 {
            if c.sh[j] != o.sh[i] || (c.alpha[j] - o.alpha[i]).abs() > 1e-6 {
                continue;
            }
            let same = (0..3).all(|k| (c.scale[j][k] - o.scale[i][k]).abs() < 1e-6);
            let half = (0..3).all(|k| (c.scale[j][k] * 0.7 - o.scale[i][k]).abs() < 1e-6);
            let near = (0..3).all(|k| (c.pos[j][k] - o.pos[i][k]).abs() < 0.31 * c.scale[j][k].max(1e-4) + 6e-4);
            if near && (same || half) {
                hit = true;
                break;
            }
        }
        if hit {
            ok += 1;
        }
    }
    assert_eq!(ok, o.len(), "有 {} 颗对不上父", o.len() - ok);
}

#[test]
fn prune_drops_only_low_alpha() {
    use depth_contract::budget::Cloud;
    use depth_contract::splat::wall_cloud_hi;
    use depth_contract::train::prune_alpha;
    let mut c = wall_cloud_hi(128, 0x61a2);
    for i in 0..128 {
        if i % 5 == 0 {
            c.alpha[i] = 0.005;
        }
    }
    let o = prune_alpha(&c, 0.02);
    let expect = 128 - (0..128).filter(|i| i % 5 == 0).count();
    assert_eq!(o.len(), expect);
    assert!(o.alpha.iter().all(|a| *a >= 0.02), "剪完还有低不透明度");
    // 顺序保持：第一个保留的一定是原 index 1
    assert_eq!(o.pos[0], c.pos[1]);
    let all_pos: Cloud = o;
    assert!(all_pos.scale.iter().all(|s| s[0] > 0.0 && s[1] > 0.0 && s[2] > 0.0));
}

#[test]
fn split_cloud_still_matches_render_ewa() {
    use depth_contract::math::Vec3;
    use depth_contract::splat::{render_ewa, wall_cloud_hi, View};
    use depth_contract::train::{split_selected, Train};
    let mut c = wall_cloud_hi(512, 0x61a3);
    for s in c.scale.iter_mut() {
        *s = [0.14, 0.14, 0.06];
    }
    let sel: Vec<usize> = (0..512).filter(|i| i % 2 == 0).collect();
    let mut o = split_selected(&c, &sel);
    for i in 0..o.len() {
        o.pos[i][2] = 9.0 + 0.001 * (i as f32) / (o.len() as f32);
    }
    let v = View::new(
        160,
        120,
        Vec3::new(-4.0, -0.3, 1.0),
        Vec3::new(-2.2, -0.105, 9.0).normalize(),
        Vec3::new(0.0, 1.0, 0.0),
        60.0,
    );
    let a = Train::new(o.clone()).render(&v);
    let b = render_ewa(&o, &v, 0, true);
    let mut mx = 0.0f32;
    for i in 0..a.rgb.len() {
        mx = mx.max((a.rgb[i] - b.rgb[i]).abs());
    }
    println!("[contract] 分裂后的点云前向 vs render_ewa：{mx:.6}");
    assert!(mx < 1e-3, "分裂后的点云前向不一致：{mx}");
}

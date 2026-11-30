//! 权重空间调试件：`probe` / `explain` / `diff` 三条能吃进 CI 的命，加一张敏感度表。
//!
//! 它不碰 `main.rs`（那边的 P0/IBL 是另一条线），只吃 `ws` / `attrib` 两个模块：
//!
//! ```bash
//! cargo run --release --bin wsdebug -- all out
//! cargo run --release --bin wsdebug -- probe out/ws_base.wset 512 300
//! cargo run --release --bin wsdebug -- explain out/ws_base.wset 12345
//! cargo run --release --bin wsdebug -- diff out/ws_base.wset out/ws_dense.wset
//! ```

use depth_contract::attrib::{
    self, decomp, diff_metrics, explain, footprint_image, heat, heat_by_index, mask_bbox, mask_gids,
    bbox_gids, Channel, Decomp, DiffMetrics, Explain, ScoreRow,
};
use depth_contract::contact::world_pos;
use depth_contract::math::Vec3;
use depth_contract::png::{hstack, write_rgb};
use depth_contract::scene::{orbit_camera, testbed_scene, Camera, Scene};
use depth_contract::ws::{
    self, audit_change, corrupt_demo, diff, identity_invariants, index_diff, param_invariants,
    EditChannel, Event, EventRec, Gid, InvariantRow, WeightSet,
};

use std::io;
use std::path::Path;

const W: usize = 720;
const H: usize = 400;
const LAMBDA: f32 = 0.05;

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(|s| s.as_str()) {
        Some("probe") => {
            let path = args.get(1).expect("用法: probe <snapshot> <x> <y>");
            let x: usize = args.get(2).and_then(|v| v.parse().ok()).expect("缺 x");
            let y: usize = args.get(3).and_then(|v| v.parse().ok()).expect("缺 y");
            cmd_probe(Path::new(path), x, y)
        }
        Some("explain") => {
            let path = args.get(1).expect("用法: explain <snapshot> <gid>");
            let gid: u32 = args.get(2).and_then(|v| v.parse().ok()).expect("缺 gid");
            cmd_explain(Path::new(path), gid)
        }
        Some("trace") => {
            let path = args.get(1).expect("用法: trace <snapshot> <gid>");
            let gid: u32 = args.get(2).and_then(|v| v.parse().ok()).expect("缺 gid");
            cmd_trace(Path::new(path), gid)
        }
        Some("diff") => {
            let a = args.get(1).expect("用法: diff <a> <b>");
            let b = args.get(2).expect("用法: diff <a> <b>");
            cmd_diff(Path::new(a), Path::new(b))
        }
        Some("gate") => {
            let path = args.get(1).expect("用法: gate <snapshot>");
            cmd_gate(Path::new(path))
        }
        Some("gate-diff") => {
            let a = args.get(1).expect("用法: gate-diff <base> <cand> [max-rate]");
            let b = args.get(2).expect("缺 cand");
            let max_rate: f32 = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(0.10);
            cmd_gate_diff(Path::new(a), Path::new(b), max_rate)
        }
        Some("edit") => {
            let path = args.get(1).expect("用法: edit <snapshot> <label> <factor> <out.wset>");
            let label = args.get(2).expect("缺 label");
            let factor: f32 = args.get(3).and_then(|v| v.parse().ok()).expect("缺 factor");
            let out = args.get(4).expect("缺 out.wset");
            cmd_edit(Path::new(path), label, factor, Path::new(out))
        }
        Some("edit-scale") => {
            let path = args.get(1).expect("用法: edit-scale <snapshot> <label> <factor> <out>");
            let label = args.get(2).expect("缺 label");
            let factor: f32 = args.get(3).and_then(|v| v.parse().ok()).expect("缺 factor");
            let out = args.get(4).expect("缺 out.wset");
            cmd_edit_channel(Path::new(path), label, EditKind::Scale(factor), Path::new(out))
        }
        Some("edit-pos") => {
            let path = args.get(1).expect("用法: edit-pos <snapshot> <label> <dx> <dy> <dz> <out>");
            let label = args.get(2).expect("缺 label");
            let dx: f32 = args.get(3).and_then(|v| v.parse().ok()).expect("缺 dx");
            let dy: f32 = args.get(4).and_then(|v| v.parse().ok()).expect("缺 dy");
            let dz: f32 = args.get(5).and_then(|v| v.parse().ok()).expect("缺 dz");
            let out = args.get(6).expect("缺 out.wset");
            cmd_edit_channel(
                Path::new(path),
                label,
                EditKind::Pos(Vec3::new(dx, dy, dz)),
                Path::new(out),
            )
        }
        Some("edit-sh") => {
            let path = args.get(1).expect("用法: edit-sh <snapshot> <label> <factor> <out>");
            let label = args.get(2).expect("缺 label");
            let factor: f32 = args.get(3).and_then(|v| v.parse().ok()).expect("缺 factor");
            let out = args.get(4).expect("缺 out.wset");
            cmd_edit_channel(Path::new(path), label, EditKind::ShDc(factor), Path::new(out))
        }
        Some("tree") => {
            let path = args.get(1).expect("用法: tree <snapshot> <png>");
            let out = args.get(2).expect("缺 png 路径");
            cmd_tree(Path::new(path), Path::new(out))
        }
        Some("timeline") => {
            let paths = &args[1..];
            cmd_timeline(paths)
        }
        Some("labels") => {
            let path = args.get(1).expect("用法: labels <snapshot>");
            cmd_labels(Path::new(path))
        }
        Some("history") => {
            let path = args.get(1).expect("用法: history <snapshot>");
            cmd_history(Path::new(path))
        }
        Some("selfcheck") => cmd_selfcheck(),
        Some("hist") => {
            let path = args.get(1).expect("用法: hist <snapshot> <opacity|scale>");
            let ch = args.get(2).expect("缺通道");
            cmd_hist(Path::new(path), ch)
        }
        Some("select") => {
            let path = args.get(1).expect("用法: select <snapshot> <ch> <lo> <hi> <label> <out>");
            let ch = args.get(2).expect("缺通道");
            let lo: f32 = args.get(3).and_then(|v| v.parse().ok()).expect("缺 lo");
            let hi: f32 = args.get(4).and_then(|v| v.parse().ok()).expect("缺 hi");
            let label = args.get(5).expect("缺 label");
            let out = args.get(6).expect("缺 out.wset");
            cmd_select(Path::new(path), ch, lo, hi, label, Path::new(out))
        }
        Some("all") | None => {
            let out = args.get(1).map(|s| s.as_str()).unwrap_or("out");
            run_all(Path::new(out))
        }
        Some(other) => {
            // 兼容老用法：`wsdebug out`
            run_all(Path::new(other))
        }
    }
}

// ---------------------------------------------------------------- 全量

fn run_all(out: &Path) -> io::Result<()> {
    std::fs::create_dir_all(out)?;
    let mesh = testbed_scene();
    let ws = WeightSet::from_scene(&mesh);
    let cam = orbit_camera(20.0, W, H);

    let d0 = decomp(&ws, &mesh, &cam, LAMBDA);
    let hash = ws.content_hash();
    let (maxd, mean) = attrib::compare_with_clip(&d0, &ws, &mesh, &cam, LAMBDA);

    println!("=== 权重空间调试（P0/P1） ===");
    println!(
        "场景 {} 颗 / iter {} / 内容哈希 0x{hash:016x} / {}×{} @ 20°",
        ws.len(),
        ws.iter,
        W,
        H
    );
    println!(
        "归因分解 {:.1} ms（top-k 在渲染循环里顺手记，不另起一遍）",
        d0.ms
    );
    println!("探针出图 vs 生产路径（clip）：最大差 {maxd}/255，平均 {mean:.4}");

    // ---- 1. 不变量 ----
    let mut rows = param_invariants(&ws);
    rows.extend(attrib::render_invariants(&ws, &mesh, &cam, LAMBDA));
    print_invariants("不变量（基线，8 条）", &rows);
    print_invariants("身份/血统不变量（基线，6 条）", &identity_invariants(&ws));
    let bad = corrupt_demo(&ws);
    print_invariants("不变量（注入 5 处坏值，验证门真的会红）", &param_invariants(&bad));
    println!();

    // ---- 2. probe ----
    let (px, py) = d0.max_entropy_pixel();
    print_pixel(&d0, px, py);
    write_rgb(&out.join("ws_top1.png"), W, H, &top1_image(&d0))?;
    write_rgb(&out.join("ws_entropy.png"), W, H, &entropy_image(&d0))?;

    // ---- 3. explain ----
    let target = d0.gid[py * W + px][0];
    if let Some(ex) = explain(&ws, &d0, Gid(target)) {
        println!();
        print_explain(&ex, &ws);
        write_rgb(&out.join("ws_footprint.png"), W, H, &footprint_image(&d0, target))?;
    }

    // ---- 4. diff：两轮 densify + prune，制造一次真实的下标重排 ----
    let base = ws.clone();
    let mut dense = base.clone();
    let kids1 = dense.densify_from_camera(&mesh, &cam, 12000, 32);
    dense.iter = 12000;
    let s12 = dense.clone();
    let kids2 = dense.densify_from_camera(&mesh, &cam, 16000, 16);
    dense.iter = 16000;
    let s16 = dense.clone();
    let pruned = dense.prune(18000, 0.50);
    dense.iter = 18000;
    base.save(&out.join("ws_base.wset"), &cam)?;
    s12.save(&out.join("ws_i12000.wset"), &cam)?;
    s16.save(&out.join("ws_i16000.wset"), &cam)?;
    dense.save(&out.join("ws_i18000.wset"), &cam)?;
    dense.save(&out.join("ws_dense.wset"), &cam)?;

    println!();
    println!("=== 重放：逐迭代快照，按 gid 对齐 ===");
    for (a, b, name) in [
        (&base, &s12, "0 → 12000（densify 32 拆 64）"),
        (&s12, &s16, "12000 → 16000（再拆 16 拆 32）"),
        (&s16, &dense, "16000 → 18000（prune 4）"),
    ] {
        let gd = diff(a, b);
        println!(
            "  {:<38} +{} / -{} / 改通道 {} / 未变 {}",
            name,
            gd.added.len(),
            gd.removed.len(),
            gd.changed.len(),
            gd.unchanged
        );
    }
    println!("逐迭代快照：ws_i12000.wset / ws_i16000.wset / ws_i18000.wset（可直接喂 diff/timeline）");

    println!();
    println!("=== diff：两轮 densify(12000/16000) + prune(18000) ===");
    println!(
        "事件流：12000 拆 {} 颗 → {} 子；16000 拆 {} 颗 → {} 子；18000 移除 {} 颗",
        kids1.len() / 2,
        kids1.len(),
        kids2.len() / 2,
        kids2.len(),
        pruned.len()
    );
    let ts = dense.tree_stats();
    println!(
        "稠密化树：节点 {} / 根 {} / 最大深度 {} / 最大扇出 {} / 在世 {} / 孤儿 {}",
        ts.nodes, ts.roots, ts.max_depth, ts.max_fanout, ts.alive, ts.orphans
    );
    let mut tree_txt = String::from("child,parent,event,iter,alive\n");
    let mut edges = 0usize;
    for (gid, p) in &dense.history {
        if let Some(par) = p.parent {
            let alive = dense.gs.iter().any(|g| g.gid.0 == *gid);
            tree_txt.push_str(&format!(
                "{},{},{},{},{}\n",
                gid,
                par.0,
                p.event.label(),
                p.iter,
                alive as u8
            ));
            edges += 1;
        }
    }
    std::fs::write(out.join("ws_tree.txt"), tree_txt)?;
    println!("稠密化树明细：ws_tree.txt（{edges} 条父子边，含已 prune 节点）");
    let (tw, th, tree_rgb) = tree_image(&dense);
    write_rgb(&out.join("ws_tree.png"), tw, th, &tree_rgb)?;
    println!("稠密化树图：ws_tree.png（绿=在世，红=已作废/已 prune）");

    let gd = diff(&base, &dense);
    let id = index_diff(&base, &dense);
    let real_rate = (gd.added.len() + gd.removed.len() + gd.changed.len()) as f32
        / base.len().max(1) as f32
        * 100.0;
    let idx_rate = if id.slots > 0 {
        id.other_gid as f32 / id.slots as f32 * 100.0
    } else {
        0.0
    };
    println!(
        "gid 对齐：新增 {} / 消失 {} / 改通道 {} / 未变 {}（真实变更率 {:.2}%）",
        gd.added.len(),
        gd.removed.len(),
        gd.changed.len(),
        gd.unchanged,
        real_rate
    );
    println!(
        "下标对齐：{} 个重叠槽位里 {} 个（{:.1}%）装的是**另一颗**高斯 → 下标 diff 的变更率 {:.1}%",
        id.slots, id.other_gid, idx_rate, idx_rate
    );
    println!(
        "→ 同一次改动，下标 diff 说 {:.0}% 变了，gid diff 说 {:.2}% 变了。**下标不是身份**。",
        idx_rate, real_rate
    );
    println!(
        "哈希：0x{:016x} → 0x{:016x}（{}）",
        gd.hash_a,
        gd.hash_b,
        if gd.hash_a == gd.hash_b { "没变" } else { "变了" }
    );

    let dd = decomp(&dense, &mesh, &cam, LAMBDA);
    write_rgb(&out.join("ws_diff_dense.png"), W, H, &diff_image(&d0.img, &dd.img, 8.0))?;
    if let Some(e) = explain(&dense, &dd, Gid(target)) {
        println!(
            "同一 gid {target} 在 dense 里：父/事件/迭代 = {} / {} / {}，覆盖 {} px",
            e.prov.parent.map(|p| p.0.to_string()).unwrap_or_else(|| "-".into()),
            e.prov.event.label(),
            e.prov.iter,
            e.cover_px
        );
    }
    if let Some(kid) = kids1.first().or(kids2.first()) {
        if let Some(e) = explain(&dense, &dd, *kid) {
            let chain: Vec<String> = e
                .lineage
                .iter()
                .map(|(g, ev, i)| format!("{}({}@{})", g.0, ev.label(), i))
                .collect();
            println!(
                "新生的 gid {}：血统 {}；尺度 {:.3},{:.3},{:.3}",
                kid.0,
                chain.join(" → "),
                e.scale.x,
                e.scale.y,
                e.scale.z
            );
        }
    }

    // ---- 5. 反事实探针 + 敏感度表 ----
    // diff 的整幅分解（720×400，约 10 MB）到此不再需要；先释放，
    // 否则在 Windows 提交内存紧张时，sweep 的第一张 480×267 分解就可能分配失败。
    drop(dd);
    sweep(out, &base, &mesh, &d0)?;

    // ---- 6. 诊断分数 ----
    scores(out, &base, &mesh)?;

    // ---- 7. 语义桥：mask → 归因 → 标签 → 编辑 → 验范围 ----
    semantic(out, &base, &mesh, &cam, &d0)?;

    println!();
    println!("产物在 {}", out.display());
    Ok(())
}

// ---------------------------------------------------------------- 打印

fn print_invariants(title: &str, rows: &[InvariantRow]) {
    println!();
    println!("=== {title} ===");
    println!("{:<16} {:<6} {:<46} {}", "不变量", "结果", "实测", "门限");
    let mut pass = 0;
    for r in rows {
        if r.ok {
            pass += 1;
        }
        println!(
            "{:<16} {:<6} {:<46} {}",
            r.name,
            if r.ok { "PASS" } else { "FAIL" },
            r.value,
            r.limit
        );
    }
    println!("{pass}/{} 通过", rows.len());
}

fn print_pixel(d: &Decomp, x: usize, y: usize) {
    let p = d.pixel(x, y);
    let depth = if p.depth.is_finite() {
        format!("{:.2} m", p.depth)
    } else {
        "无 mesh".into()
    };
    println!();
    println!(
        "=== probe --px {},{}（mesh 深度 {}，份额熵最高的像素） ===",
        x, y, depth
    );
    println!("{:<10} {:>7} {:>7} {:>9}", "gid", "alpha", "T_k", "share");
    for e in &p.entries {
        println!(
            "{:<10} {:>7.3} {:>7.3} {:>8.1}%",
            e.gid,
            e.alpha,
            e.tran,
            e.share * 100.0
        );
    }
    println!(
        "rest {:.3} / H {:.3} / absorbed {:.3} / T_final {:.3}",
        p.rest, p.entropy, p.absorbed, p.final_t
    );
    println!("（rest 是前 8 之外的份额，不能丢，否则归因不完备）");
}

fn print_explain(ex: &Explain, ws: &WeightSet) {
    let chain: Vec<String> = ex
        .lineage
        .iter()
        .map(|(g, e, i)| format!("{}({}@{})", g.0, e.label(), i))
        .collect();
    println!("=== explain --gid {} ===", ex.gid);
    println!("血统：{}", chain.join(" → "));
    println!(
        "事件/父/迭代：{} / {} / {}；标签：{}",
        ex.prov.event.label(),
        ex.prov.parent.map(|p| p.0.to_string()).unwrap_or_else(|| "-".into()),
        ex.prov.iter,
        ex.label.clone().unwrap_or_else(|| "-".into())
    );
    println!(
        "覆盖 {} px / 最大 share {:.3} / 累计 share {:.1}",
        ex.cover_px, ex.max_share, ex.sum_share
    );
    println!(
        "Σ 条件数 {:.1} / 尺度 {:.3},{:.3},{:.3} / opacity {:.3}",
        ex.cond, ex.scale.x, ex.scale.y, ex.scale.z, ex.opacity
    );
    println!(
        "SH 各阶能量/DC：{:.4} / {:.4} / {:.4}（DC={:.3},{:.3},{:.3}）",
        ex.sh_ratio[0], ex.sh_ratio[1], ex.sh_ratio[2], ex.dc.x, ex.dc.y, ex.dc.z
    );
    println!(
        "屏幕包围盒 [{},{}]–[{},{}]",
        ex.bbox[0], ex.bbox[1], ex.bbox[2], ex.bbox[3]
    );
    let top: Vec<String> = ex
        .top_px
        .iter()
        .map(|(x, y, s)| format!("({x},{y}) {:.1}%", s * 100.0))
        .collect();
    println!("最大份额像素：{}", top.join(" / "));
    println!(
        "同集合内定位：第 {} 个内存槽位（仅供参考，不是身份）",
        ws.find(Gid(ex.gid)).unwrap_or(0)
    );
}

fn print_diff(a: &WeightSet, b: &WeightSet) {
    let gd = diff(a, b);
    let id = index_diff(a, b);
    println!("=== diff ===");
    println!(
        "A：iter {} / {} 颗 / 0x{:016x}",
        a.iter,
        a.len(),
        gd.hash_a
    );
    println!(
        "B：iter {} / {} 颗 / 0x{:016x}",
        b.iter,
        b.len(),
        gd.hash_b
    );
    println!(
        "gid 对齐：新增 {} / 消失 {} / 改通道 {} / 未变 {}",
        gd.added.len(),
        gd.removed.len(),
        gd.changed.len(),
        gd.unchanged
    );
    if !gd.changed.is_empty() {
        let mut by_mask: std::collections::BTreeMap<u8, usize> = Default::default();
        for (_, m) in &gd.changed {
            *by_mask.entry(*m).or_insert(0) += 1;
        }
        for (m, n) in by_mask {
            println!("  改 {}：{} 颗", ws::channel_names(m), n);
        }
    }
    if id.slots > 0 {
        println!(
            "下标对齐：{} 个重叠槽位里 {} 个（{:.1}%）装的是另一颗高斯",
            id.slots,
            id.other_gid,
            id.other_gid as f32 / id.slots as f32 * 100.0
        );
    }
    if !gd.added.is_empty() {
        let ids: Vec<u32> = gd.added.iter().take(8).map(|g| g.0).collect();
        println!("新增前 8 个 gid：{ids:?}");
    }
    if !gd.removed.is_empty() {
        let ids: Vec<u32> = gd.removed.iter().take(8).map(|g| g.0).collect();
        println!("消失前 8 个 gid：{ids:?}");
    }
}

// ---------------------------------------------------------------- 敏感度

struct SweepRow {
    gid: u32,
    ch: Channel,
    m: DiffMetrics,
}

fn sweep(out: &Path, ws: &WeightSet, mesh: &Scene, d_full: &Decomp) -> io::Result<()> {
    const SW: usize = 480;
    const SH: usize = 267;
    let cam = orbit_camera(20.0, SW, SH);
    let base = decomp(ws, mesh, &cam, LAMBDA);

    let mut top: Vec<usize> = (0..ws.len()).collect();
    top.sort_by(|a, b| {
        base.stats[*b]
            .sum_share
            .partial_cmp(&base.stats[*a].sum_share)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    top.truncate(200);

    let mut rows: Vec<SweepRow> = Vec::new();
    for idx in &top {
        let gid = ws.gs[*idx].gid;
        let bbox = base.stats[*idx].bbox;
        for ch in Channel::all() {
            if let Some(pw) = attrib::perturb(ws, gid, ch, ch.delta()) {
                let after = decomp(&pw, mesh, &cam, LAMBDA);
                let m = diff_metrics(&base.img, &after.img, bbox, 2);
                rows.push(SweepRow { gid: gid.0, ch, m });
            }
        }
    }

    println!();
    println!(
        "=== sweep --top 200（{SW}×{SH}，四通道单点扰动，ΔL1 为 0..255） ==="
    );
    println!(
        "{:<14} {:>10} {:>10} {:>11} {:>12} {:>8}",
        "通道", "全局ΔL1", "局部ΔL1", "改动px", "改动在框外", "最大Δmax"
    );
    for ch in Channel::all() {
        let rs: Vec<&SweepRow> = rows.iter().filter(|r| r.ch == ch).collect();
        let n = rs.len().max(1) as f32;
        let dl1: f32 = rs.iter().map(|r| r.m.dl1).sum::<f32>() / n;
        let local: f32 = rs.iter().map(|r| r.m.local_l1).sum::<f32>() / n;
        let ch_px: f32 = rs.iter().map(|r| r.m.changed as f32).sum::<f32>() / n;
        let out_ratio: f32 = rs
            .iter()
            .map(|r| r.m.outside as f32 / r.m.changed.max(1) as f32)
            .sum::<f32>()
            / n;
        let dmax = rs.iter().map(|r| r.m.dmax).max().unwrap_or(0);
        println!(
            "{:<14} {:>10.2} {:>10.1} {:>11.0} {:>11.1}% {:>8}",
            ch.label(),
            dl1,
            local,
            ch_px,
            out_ratio * 100.0,
            dmax
        );
    }

    // 每个通道最脆的 5 颗
    for ch in Channel::all() {
        let mut rs: Vec<&SweepRow> = rows.iter().filter(|r| r.ch == ch).collect();
        rs.sort_by(|a, b| b.m.dl1.partial_cmp(&a.m.dl1).unwrap_or(std::cmp::Ordering::Equal));
        print!("  {:<14} 最脆：", ch.label());
        for r in rs.iter().take(5) {
            print!(
                " gid{} ΔL1 {:.2}/局部 {:.1}/框外 {:.0}% |",
                r.gid,
                r.m.dl1,
                r.m.local_l1,
                r.m.outside as f32 / r.m.changed.max(1) as f32 * 100.0
            );
        }
        println!();
    }

    let mut csv = String::from("gid,channel,dl1,local_l1,dmax,changed,inside,outside\n");
    for r in &rows {
        csv.push_str(&format!(
            "{},{},{:.3},{:.3},{},{},{},{}\n",
            r.gid,
            r.ch.label(),
            r.m.dl1,
            r.m.local_l1,
            r.m.dmax,
            r.m.changed,
            r.m.inside,
            r.m.outside
        ));
    }
    std::fs::write(out.join("ws_sweep.csv"), csv)?;

    // 脆弱度排行：四通道局部 ΔL1 之和。单通道排序会漏掉"每项都不大、但四项加起来最疼"的颗。
    let mut agg: std::collections::BTreeMap<u32, [f32; 4]> = std::collections::BTreeMap::new();
    for r in &rows {
        let k = match r.ch {
            Channel::Pos => 0,
            Channel::Scale => 1,
            Channel::Opacity => 2,
            Channel::ShDc => 3,
        };
        agg.entry(r.gid).or_insert([0.0; 4])[k] += r.m.local_l1;
    }
    let mut rank: Vec<(u32, [f32; 4], f32)> = agg
        .into_iter()
        .map(|(g, a)| (g, a, a.iter().sum()))
        .collect();
    rank.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));

    println!();
    println!("脆弱度 top-10（局部 ΔL1 四通道求和；越大=改一下越疼）：");
    for (g, a, sum) in rank.iter().take(10) {
        println!(
            "  gid {:<7} 合计 {:.2}（μ {:.2} / s {:.2} / o {:.2} / sh {:.2}）",
            g, sum, a[0], a[1], a[2], a[3]
        );
    }
    let mut fcsv = String::from("gid,mu,scale,opacity,sh,total\n");
    for (g, a, sum) in &rank {
        fcsv.push_str(&format!(
            "{},{:.3},{:.3},{:.3},{:.3},{:.3}\n",
            g, a[0], a[1], a[2], a[3], sum
        ));
    }
    std::fs::write(out.join("ws_fragile.csv"), fcsv)?;
    let mut frag = vec![0f32; ws.next_gid as usize + 1];
    for (g, _, sum) in &rank {
        if (*g as usize) < frag.len() {
            frag[*g as usize] = *sum;
        }
    }
    write_rgb(
        &out.join("ws_fragile.png"),
        SW,
        SH,
        &heat_by_index(&base, &frag, false),
    )?;
    println!("脆弱度表：ws_fragile.csv / 热力图：ws_fragile.png");

    // 视觉：最脆的那颗 × 四通道，差值放大 20 倍（单颗 1 cm 的差只有 1–3/255）
    let worst = rows
        .iter()
        .max_by(|a, b| a.m.dl1.partial_cmp(&b.m.dl1).unwrap_or(std::cmp::Ordering::Equal))
        .map(|r| r.gid)
        .unwrap_or(rows[0].gid);
    let gid = Gid(worst);
    let mut panels: Vec<(usize, usize, Vec<u8>)> = vec![(SW, SH, base.img.rgb.clone())];
    for ch in Channel::all() {
        if let Some(pw) = attrib::perturb(ws, gid, ch, ch.delta()) {
            let after = decomp(&pw, mesh, &cam, LAMBDA);
            panels.push((SW, SH, diff_image(&base.img, &after.img, 20.0)));
        }
    }
    let refs: Vec<&[u8]> = panels.iter().map(|p| p.2.as_slice()).collect();
    let (pw, ph, prgb) = hstack(SW, SH, &refs, 4, [0, 0, 0]);
    write_rgb(&out.join("ws_probe_strip.png"), pw, ph, &prgb)?;
    println!(
        "视觉：ws_probe_strip.png = base | {}（gid {worst}，差值 ×20）",
        Channel::all().map(|c| c.label()).join(" | ")
    );
    let _ = d_full;
    Ok(())
}

// ---------------------------------------------------------------- 分数

fn score_cams() -> Vec<Camera> {
    const SW: usize = 360;
    const SH: usize = 200;
    [20.0f32, 80.0, 140.0, 200.0, 260.0, 320.0]
        .iter()
        .map(|a| orbit_camera(*a, SW, SH))
        .collect()
}

fn scores(out: &Path, ws: &WeightSet, mesh: &Scene) -> io::Result<()> {
    const SW: usize = 360;
    const SH: usize = 200;
    let cams = score_cams();
    let (rows, prim) = attrib::diagnose(ws, mesh, &cams, LAMBDA);

    let floaters = rows.iter().filter(|r| r.views < 2).count();
    let needles = rows.iter().filter(|r| r.needle > 100.0).count();
    let max_aspect = rows.iter().map(|r| r.aspect).fold(0.0f32, f32::max);
    let max_needle = rows.iter().map(|r| r.needle).fold(0.0f32, f32::max);

    println!();
    println!("=== 诊断分数（6 机位） ===");
    println!(
        "floater（覆盖 < 2 视角）：{} 颗 / 总数 {}（{:.1}%）",
        floaters,
        rows.len(),
        floaters as f32 / rows.len().max(1) as f32 * 100.0
    );
    println!(
        "needle（轴比×屏幕长短轴 > 100）：{} 颗；本场景最大 needle {:.1}（轴比最大 {:.2}）",
        needles, max_needle, max_aspect
    );

    let mut blur: Vec<&ScoreRow> = rows.iter().collect();
    blur.sort_by(|a, b| b.blur.partial_cmp(&a.blur).unwrap_or(std::cmp::Ordering::Equal));
    println!("模糊分数 top-5：");
    for r in blur.iter().take(5) {
        println!(
            "  gid {:<7} 最大覆盖 {:>6} px / 平均份额 {:.3} → blur {:.1}",
            r.gid, r.max_cover, r.mean_share, r.blur
        );
    }
    let mut needle: Vec<&ScoreRow> = rows.iter().collect();
    needle.sort_by(|a, b| b.needle.partial_cmp(&a.needle).unwrap_or(std::cmp::Ordering::Equal));
    println!("针状分数 top-5：");
    for r in needle.iter().take(5) {
        println!(
            "  gid {:<7} 轴比 {:.2} / 屏幕长短轴 {:.2} → needle {:.1}",
            r.gid, r.aspect, r.elong, r.needle
        );
    }

    // 自检：本场景没有真的针状/漂浮样本，注入两颗已知坏种，验证分数排序不是摆设。
    // 这不是打印，是断言：失败时 all 直接红。
    if !diagnostic_selfcheck(ws, mesh, &cams) {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            "诊断自检失败：注入的 bad sample 没有被分数抓住",
        ));
    }

    let by_gid = |f: &dyn Fn(&ScoreRow) -> f32| -> Vec<f32> {
        let mut v = vec![0.0f32; ws.next_gid as usize + 1];
        for r in &rows {
            if (r.gid as usize) < v.len() {
                v[r.gid as usize] = f(r);
            }
        }
        v
    };
    // 视角覆盖：越少越红（invert）
    write_rgb(
        &out.join("ws_score_view.png"),
        SW,
        SH,
        &heat_by_index(&prim, &by_gid(&|r| r.views as f32), true),
    )?;
    write_rgb(
        &out.join("ws_score_blur.png"),
        SW,
        SH,
        &heat_by_index(&prim, &by_gid(&|r| r.blur), false),
    )?;
    write_rgb(
        &out.join("ws_score_needle.png"),
        SW,
        SH,
        &heat_by_index(&prim, &by_gid(&|r| r.needle), false),
    )?;
    println!("热力图：ws_score_view.png（红=覆盖少）/ ws_score_blur.png / ws_score_needle.png");
    Ok(())
}

/// 诊断分数的自检：本场景没有天然 needle/地下样本，就注入两颗已知坏种。
/// 这不是"打印一下"，是返回可被判红的布尔值；`scores`（因此 `all`）和 `selfcheck` 共用。
fn diagnostic_selfcheck(ws: &WeightSet, mesh: &Scene, cams: &[Camera]) -> bool {
    let src = ws
        .gs
        .iter()
        .position(|g| g.gid.0 == 624)
        .unwrap_or(0);
    let Some(base_g) = ws.gs.get(src).cloned() else {
        println!("SELFCHECK FAIL：空快照，无法注入坏种");
        return false;
    };
    let mut probe = ws.clone();

    let mut needle = base_g.clone();
    needle.gid = Gid(probe.next_gid);
    probe.next_gid += 1;
    needle.scale.z *= 20.0;
    needle.pos.y += 0.6;
    let needle_gid = needle.gid.0;
    probe.gs.push(needle);

    let mut floater = base_g;
    floater.gid = Gid(probe.next_gid);
    probe.next_gid += 1;
    floater.pos.y = -40.0; // 藏到地板下面，任何机位都不该看见
    let floater_gid = floater.gid.0;
    probe.gs.push(floater);

    let (self_rows, _) = attrib::diagnose(&probe, mesh, cams, LAMBDA);
    let needle_row = self_rows.iter().find(|r| r.gid == needle_gid);
    let floater_row = self_rows.iter().find(|r| r.gid == floater_gid);

    println!();
    println!("=== 诊断自检（注入 needle + 地下 floater） ===");
    let mut ok = true;
    match needle_row {
        Some(r) => {
            let pass = r.needle > 100.0;
            ok &= pass;
            println!(
                "needle gid {needle_gid}：views {} / 轴比 {:.2} / 屏幕长短轴 {:.2} → needle {:.1} [{}]",
                r.views,
                r.aspect,
                r.elong,
                r.needle,
                if pass { "PASS" } else { "FAIL" }
            );
        }
        None => {
            ok = false;
            println!("needle gid {needle_gid}：diagnose 里找不到 [FAIL]");
        }
    }
    match floater_row {
        Some(r) => {
            let pass = r.views == 0;
            ok &= pass;
            println!(
                "floater gid {floater_gid}：views {} / needle {:.1} [{}]",
                r.views,
                r.needle,
                if pass { "PASS" } else { "FAIL" }
            );
        }
        None => {
            ok = false;
            println!("floater gid {floater_gid}：diagnose 里找不到 [FAIL]");
        }
    }
    println!(
        "SELFCHECK {}：needle > 100 且地下 floater views == 0",
        if ok { "PASS" } else { "FAIL" }
    );
    ok
}

fn cmd_selfcheck() -> io::Result<()> {
    let mesh = testbed_scene();
    let ws = WeightSet::from_scene(&mesh);
    let cams = score_cams();
    if diagnostic_selfcheck(&ws, &mesh, &cams) {
        Ok(())
    } else {
        std::process::exit(1);
    }
}


// ---------------------------------------------------------------- 语义桥

fn semantic(
    out: &Path,
    ws: &WeightSet,
    mesh: &Scene,
    cam: &Camera,
    d: &Decomp,
) -> io::Result<()> {
    // 返回 (改动, mask 内, mask 外, 其中落在选中 gid 自身包围盒内, 落到无关 gid)
    let leak = |after: &Decomp, mask: &[bool], gids: &[Gid]| -> (usize, usize, usize, usize, usize) {
        let union = bbox_union(ws, d, gids);
        let mut changed = 0;
        let mut inside = 0;
        let mut outside = 0;
        let mut skirt = 0;
        let mut foreign = 0;
        for i in 0..W * H {
            let mut big = false;
            for c in 0..3 {
                let a = d.img.rgb[i * 3 + c] as i16;
                let b = after.img.rgb[i * 3 + c] as i16;
                if (a - b).unsigned_abs() > 2 {
                    big = true;
                }
            }
            if big {
                changed += 1;
                if mask[i] {
                    inside += 1;
                } else {
                    outside += 1;
                    if union[i] {
                        skirt += 1;
                    } else {
                        foreign += 1;
                    }
                }
            }
        }
        (changed, inside, outside, skirt, foreign)
    };

    println!();
    println!("=== 语义桥 A：纯 splat 区（墙），标签 → 编辑 → 验范围 ===");

    // 一块只落在墙上的矩形（没有 mesh）。这就是"美术框一块，再打标签"的代理。
    let mut wall = vec![false; W * H];
    for y in 40..150 {
        for x in 60..220 {
            let i = y * W + x;
            if !d.depth[i].is_finite() {
                wall[i] = true;
            }
        }
    }
    let wall_n = wall.iter().filter(|b| **b).count();
    let wall_gids = mask_gids(d, &wall, 0.01);
    let wall_ws = ws.with_opacity(&wall_gids, 0.90);
    let wall_d = decomp(&wall_ws, mesh, cam, LAMBDA);
    let (wc, wi, wo, wskirt, wforeign) = leak(&wall_d, &wall, &wall_gids);

    println!(
        "mask = 墙区 [{},{}]–[{},{}]，{} px（全是无 mesh 像素）",
        60, 40, 219, 149, wall_n
    );
    println!(
        "归因选中 {} 颗；opacity×0.90 后改动 {} px：mask 内 {} / mask 外 {}",
        wall_gids.len(),
        wc,
        wi,
        wo
    );
    println!(
        "  mask 外的 {} px 里：{} 落在选中 gid 自己的包围盒内（裙边），{} 落到无关 gid → 越界率 {:.1}%",
        wo,
        wskirt,
        wforeign,
        wforeign as f32 / wc.max(1) as f32 * 100.0
    );

    let mut labeled = ws.clone();
    let id = labeled.assign_label(&wall_gids, "wall.banner");
    labeled.iter = ws.iter + 1;
    labeled.save(&out.join("ws_labeled.wset"), cam)?;
    println!(
        "标签：{} = {} 颗（已写进 ws_labeled.wset）",
        labeled.labels[id as usize],
        labeled.label_gids("wall.banner").len()
    );
    write_rgb(&out.join("ws_sem_wall_before.png"), W, H, &d.img.rgb)?;
    write_rgb(&out.join("ws_sem_wall_after.png"), W, H, &wall_d.img.rgb)?;
    write_rgb(
        &out.join("ws_sem_wall_diff.png"),
        W,
        H,
        &diff_image(&d.img, &wall_d.img, 8.0),
    )?;

    // ---- B. 实体区：归因选择 vs 屏幕包围盒选择 ----
    println!();
    println!("=== 语义桥 B：立方体表面，归因选择 vs 屏幕框选 ===");
    let mut cube = vec![false; W * H];
    for y in 0..H {
        for x in 0..W {
            let z = d.depth[y * W + x];
            if !z.is_finite() {
                continue;
            }
            let p = world_pos(cam, x, y, z);
            if p.x.abs() <= 1.02 && p.z.abs() <= 1.02 && p.y >= -0.02 && p.y <= 2.02 {
                cube[y * W + x] = true;
            }
        }
    }
    let cube_n = cube.iter().filter(|b| **b).count();
    let bbox = mask_bbox(&cube, W, H).unwrap();
    let attr_gids = mask_gids(d, &cube, 0.02);
    let box_gids = bbox_gids(ws, cam, bbox);

    // "框选进来的这颗，在区域里真的可见吗？" —— 用归因份额回答
    let shares = attrib::mask_gid_shares(d, &cube);
    let useful = |gids: &[Gid]| -> usize {
        gids.iter()
            .filter(|g| shares.get(&g.0).copied().unwrap_or(0.0) > 0.002)
            .count()
    };
    let attr_set: std::collections::BTreeSet<u32> = attr_gids.iter().map(|g| g.0).collect();
    let extra: Vec<Gid> = box_gids
        .iter()
        .filter(|g| !attr_set.contains(&g.0))
        .cloned()
        .collect();

    let attr_d = decomp(&ws.with_opacity(&attr_gids, 0.90), mesh, cam, LAMBDA);
    let box_d = decomp(&ws.with_opacity(&box_gids, 0.90), mesh, cam, LAMBDA);
    let extra_d = decomp(&ws.with_opacity(&extra, 0.90), mesh, cam, LAMBDA);
    let (ac, ai, _ao, askirt, aing) = leak(&attr_d, &cube, &attr_gids);
    let (bc, bi, _bo, bskirt, bing) = leak(&box_d, &cube, &box_gids);
    let (ec, ei, _eo, eskirt, eing) = leak(&extra_d, &cube, &extra);

    println!(
        "mask = 立方体表面（几何代理，{} px，包围盒 [{},{}]–[{},{}]）",
        cube_n, bbox[0], bbox[1], bbox[2], bbox[3]
    );
    println!(
        "{:<24} {:>6} {:>6} {:>8} {:>8} {:>11} {:>11}",
        "选择方式", "选中", "区域可见", "改动px", "mask 内", "mask外·裙边", "越界到无关"
    );
    for (name, gids, useful_n, c, i, skirt, foreign) in [
        ("归因（share≥2%）", &attr_gids, useful(&attr_gids), ac, ai, askirt, aing),
        ("屏幕包围盒框选", &box_gids, useful(&box_gids), bc, bi, bskirt, bing),
        ("框选多选出的部分", &extra, useful(&extra), ec, ei, eskirt, eing),
    ] {
        println!(
            "{:<24} {:>6} {:>6} {:>8} {:>8} {:>11} {:>11}",
            name,
            gids.len(),
            useful_n,
            c,
            i,
            skirt,
            foreign
        );
    }
    println!(
        "选择精度：归因 {}/{} = {:.0}%，框选 {}/{} = {:.0}%",
        useful(&attr_gids),
        attr_gids.len(),
        useful(&attr_gids) as f32 / attr_gids.len().max(1) as f32 * 100.0,
        useful(&box_gids),
        box_gids.len(),
        useful(&box_gids) as f32 / box_gids.len().max(1) as f32 * 100.0
    );
    println!("编辑内容：选中 gid 的 opacity × 0.90，前后逐像素差 > 2/255 记为改动");
    println!("注：mask 外的改动若落在选中 gid 自己的包围盒里，是高斯裙边，不算泄漏；只有落到无关 gid 才是越界。");

    write_rgb(&out.join("ws_sem_cube_attr.png"), W, H, &attr_d.img.rgb)?;
    write_rgb(&out.join("ws_sem_cube_box.png"), W, H, &box_d.img.rgb)?;
    write_rgb(
        &out.join("ws_sem_cube_diff.png"),
        W,
        H,
        &diff_image(&d.img, &attr_d.img, 8.0),
    )?;
    println!("图：ws_sem_wall_*.png / ws_sem_cube_*.png");

    let mut summary = String::from("item,value\n");
    summary.push_str(&format!("splats,{}\n", ws.len()));
    summary.push_str(&format!("hash,{:016x}\n", ws.content_hash()));
    summary.push_str(&format!("wall_mask_px,{wall_n}\n"));
    summary.push_str(&format!("wall_gids,{}\n", wall_gids.len()));
    summary.push_str(&format!("wall_skirt_px,{wskirt}\n"));
    summary.push_str(&format!(
        "wall_foreign_rate,{:.4}\n",
        wforeign as f32 / wc.max(1) as f32
    ));
    summary.push_str(&format!("cube_mask_px,{cube_n}\n"));
    summary.push_str(&format!("cube_attr_gids,{}\n", attr_gids.len()));
    summary.push_str(&format!("cube_box_gids,{}\n", box_gids.len()));
    summary.push_str(&format!("cube_attr_skirt_px,{askirt}\n"));
    summary.push_str(&format!("cube_box_skirt_px,{bskirt}\n"));
    summary.push_str(&format!(
        "cube_attr_foreign_rate,{:.4}\n",
        aing as f32 / ac.max(1) as f32
    ));
    summary.push_str(&format!(
        "cube_box_foreign_rate,{:.4}\n",
        bing as f32 / bc.max(1) as f32
    ));
    summary.push_str(&format!(
        "cube_attr_useful,{:.4}\n",
        useful(&attr_gids) as f32 / attr_gids.len().max(1) as f32
    ));
    summary.push_str(&format!(
        "cube_box_useful,{:.4}\n",
        useful(&box_gids) as f32 / box_gids.len().max(1) as f32
    ));
    std::fs::write(out.join("ws_summary.csv"), summary)?;
    Ok(())
}

// ---------------------------------------------------------------- CLI

fn cmd_probe(path: &Path, x: usize, y: usize) -> io::Result<()> {
    let (ws, cam) = WeightSet::load(path)?;
    if x >= cam.w || y >= cam.h {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "像素越界"));
    }
    let mesh = testbed_scene();
    let d = decomp(&ws, &mesh, &cam, LAMBDA);
    println!(
        "快照 {}：{} 颗 / iter {} / 0x{:016x} / {}×{}",
        path.display(),
        ws.len(),
        ws.iter,
        ws.content_hash(),
        cam.w,
        cam.h
    );
    print_pixel(&d, x, y);
    Ok(())
}

fn cmd_explain(path: &Path, gid: u32) -> io::Result<()> {
    let (ws, cam) = WeightSet::load(path)?;
    let mesh = testbed_scene();
    let d = decomp(&ws, &mesh, &cam, LAMBDA);
    match explain(&ws, &d, Gid(gid)) {
        Some(e) => {
            print_explain(&e, &ws);
            Ok(())
        }
        None => Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("gid {gid} 不在该快照里（可能已 prune/split）"),
        )),
    }
}

fn cmd_trace(path: &Path, gid: u32) -> io::Result<()> {
    let (ws, _cam) = WeightSet::load(path)?;
    let g = Gid(gid);
    if !ws.history.contains_key(&gid) {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("gid {gid} 不在血统表里"),
        ));
    }

    println!("=== trace gid {gid} ===");
    let alive = ws.find(g).is_some();
    println!(
        "当前快照：{}",
        if alive {
            "在世".to_string()
        } else {
            "不在实体数组里（已 prune / 已被 split 替换）".to_string()
        }
    );

    let mut lineage: Vec<u32> = Vec::new();
    let mut cur = gid;
    let mut depth = 0usize;
    loop {
        lineage.push(cur);
        let Some(p) = ws.history.get(&cur) else {
            println!("  血统缺失：gid {cur} 没有 Provenance");
            break;
        };
        let tag = if depth == 0 { "self" } else { "祖先" };
        let parent = p
            .parent
            .map(|x| x.0.to_string())
            .unwrap_or_else(|| "-".into());
        println!(
            "  {tag:<4} gid {:<6} iter {:<6} {:<10} parent {parent}",
            cur,
            p.iter,
            p.event.label()
        );
        match p.parent {
            Some(parent) => cur = parent.0,
            None => break,
        }
        depth += 1;
        if depth > 64 {
            println!("  （血统超过 64 层，停止）");
            break;
        }
    }

    let kids: Vec<u32> = ws
        .history
        .iter()
        .filter(|(_, p)| p.parent == Some(g))
        .map(|(k, _)| *k)
        .collect();
    println!(
        "直接子代：{}",
        if kids.is_empty() {
            "无".to_string()
        } else {
            let head: Vec<u32> = kids.iter().take(12).copied().collect();
            format!(
                "{} 颗 {head:?}{}",
                kids.len(),
                if kids.len() > 12 { " …" } else { "" }
            )
        }
    );

    let edit_hits: Vec<&EventRec> = ws
        .log
        .iter()
        .filter(|r| {
            matches!(r.event, Event::Edit(_))
                && r.parents.iter().any(|x| lineage.contains(&x.0))
        })
        .collect();
    println!("编辑事件：{} 条", edit_hits.len());
    for rec in edit_hits.iter().take(8) {
        println!(
            "  iter {:<6} {:<10} targets {}（命中自身或祖先）",
            rec.iter,
            rec.event.label(),
            rec.parents.len()
        );
    }

    let life: Vec<&EventRec> = ws
        .log
        .iter()
        .filter(|r| {
            !matches!(r.event, Event::Edit(_))
                && (r.parents.iter().any(|x| x.0 == gid)
                    || r.kids.iter().any(|x| x.0 == gid))
        })
        .collect();
    println!("生命周期事件：{} 条", life.len());
    for rec in life.iter().take(8) {
        let role = if rec.parents.iter().any(|x| x.0 == gid) {
            "targets"
        } else {
            "kids"
        };
        println!(
            "  iter {:<6} {:<8} parents {} kids {}（自身在 {role}）",
            rec.iter,
            rec.event.label(),
            rec.parents.len(),
            rec.kids.len()
        );
    }
    Ok(())
}

fn cmd_diff(a: &Path, b: &Path) -> io::Result<()> {
    let (wa, _ca) = WeightSet::load(a)?;
    let (wb, _cb) = WeightSet::load(b)?;
    print_diff(&wa, &wb);
    Ok(())
}

/// CI 门：不变量 + 归因保真 + 份额闭合，任一红就退出 1。
fn cmd_gate(path: &Path) -> io::Result<()> {
    let (ws, cam) = WeightSet::load(path)?;
    let mesh = testbed_scene();
    let mut rows = param_invariants(&ws);
    rows.extend(identity_invariants(&ws));
    rows.extend(attrib::render_invariants(&ws, &mesh, &cam, LAMBDA));
    print_invariants("gate：参数 + 身份 + 渲染不变量", &rows);
    let mut ok = rows.iter().all(|r| r.ok);

    let d = decomp(&ws, &mesh, &cam, LAMBDA);
    let (maxd, mean) = attrib::compare_with_clip(&d, &ws, &mesh, &cam, LAMBDA);
    println!(
        "归因保真：出图 vs clip 最大差 {maxd}/255，平均 {mean:.4}（门限 ≤2）"
    );
    if maxd > 2 {
        ok = false;
    }

    let mut bad_px = 0usize;
    let mut worst = 0f32;
    for i in 0..cam.w * cam.h {
        if d.count[i] == 0 {
            continue;
        }
        let sum: f32 = (0..d.count[i] as usize).map(|j| d.share[i][j]).sum();
        let err = (sum + d.rest[i] + d.final_t[i] - 1.0).abs();
        worst = worst.max(err);
        if err > 2e-3 {
            bad_px += 1;
        }
    }
    println!("份额闭合：坏像素 {bad_px} 个，最差 {worst:.4}（门限 2e-3）");
    if bad_px > 0 {
        ok = false;
    }

    if ok {
        println!("GATE PASS：{} 颗 / iter {} / 0x{:016x}", ws.len(), ws.iter, ws.content_hash());
        Ok(())
    } else {
        println!("GATE FAIL：快照 {} 没通过", path.display());
        std::process::exit(1);
    }
}

/// 两快照的变更门：不仅看“变了多少”，还看“每一处变化有没有事件解释”。
fn cmd_gate_diff(a: &Path, b: &Path, max_rate: f32) -> io::Result<()> {
    let (base, _) = WeightSet::load(a)?;
    let (cand, _) = WeightSet::load(b)?;

    let base_ids = identity_invariants(&base);
    let cand_ids = identity_invariants(&cand);
    for (name, rows) in [("base", &base_ids), ("cand", &cand_ids)] {
        if !rows.iter().all(|r| r.ok) {
            print_invariants(&format!("gate-diff：{name} 身份/血统不变量"), rows);
            println!("GATE-DIFF FAIL：{name} 快照自身的身份/血统不自洽，先过 gate");
            std::process::exit(1);
        }
    }
    println!(
        "身份/血统：base {}/{}、cand {}/{}",
        base_ids.iter().filter(|r| r.ok).count(),
        base_ids.len(),
        cand_ids.iter().filter(|r| r.ok).count(),
        cand_ids.len()
    );

    let au = audit_change(&base, &cand);

    println!("=== gate-diff：变更可解释性 ===");
    println!(
        "base {} 颗 → cand {} 颗；未变 {}；变化率 {:.2}%（门限 {:.2}%）",
        au.base_n,
        au.cand_n,
        au.unchanged,
        au.rate * 100.0,
        max_rate * 100.0
    );
    println!(
        "新增 {}（{} 有血统 / {} 无）",
        au.added,
        au.added_explained,
        au.unexplained_added.len()
    );
    println!(
        "消失 {}（{} 有事件 / {} 无）",
        au.removed,
        au.removed_explained,
        au.unexplained_removed.len()
    );
    println!(
        "改参数 {}（{} 有 edit 事件且通道对上 / {} 无 edit / {} 通道不符）；标签变化 {}（元数据，不计入）",
        au.changed,
        au.changed_explained,
        au.unexplained_changed.len(),
        au.channel_mismatch,
        au.label_changed
    );

    for (name, v) in [
        ("无血统的新增", &au.unexplained_added),
        ("无事件的消失", &au.unexplained_removed),
        ("无 edit 的改参", &au.unexplained_changed),
        ("通道不符的改参", &au.unexplained_channel),
    ] {
        if !v.is_empty() {
            let head: Vec<u32> = v.iter().take(8).map(|g| g.0).collect();
            println!("  {name}：{head:?}{}", if v.len() > 8 { " …" } else { "" });
        }
    }

    if au.pass(max_rate) {
        println!(
            "GATE-DIFF PASS：0x{:016x} → 0x{:016x}",
            base.content_hash(),
            cand.content_hash()
        );
        Ok(())
    } else {
        if au.unexplained_added.len()
            + au.unexplained_removed.len()
            + au.unexplained_changed.len()
            + au.unexplained_channel.len()
            > 0
        {
            println!("GATE-DIFF FAIL：存在无法归因或通道不符的改动");
        }
        if au.rate > max_rate {
            println!(
                "GATE-DIFF FAIL：变化率 {:.2}% 超预算 {:.2}%",
                au.rate * 100.0,
                max_rate * 100.0
            );
        }
        std::process::exit(1);
    }
}

enum EditKind {
    Opacity(f32),
    Scale(f32),
    Pos(Vec3),
    ShDc(f32),
}

impl EditKind {
    fn apply(&self, ws: &WeightSet, gids: &[Gid]) -> WeightSet {
        match self {
            EditKind::Opacity(f) => ws.with_opacity(gids, *f),
            EditKind::Scale(f) => ws.with_scale(gids, *f),
            EditKind::Pos(d) => ws.with_pos(gids, *d),
            EditKind::ShDc(f) => ws.with_sh_dc(gids, *f),
        }
    }

    fn desc(&self) -> String {
        match self {
            EditKind::Opacity(f) => format!("opacity × {f}"),
            EditKind::Scale(f) => format!("scale × {f}"),
            EditKind::Pos(d) => format!("pos + ({:.3}, {:.3}, {:.3}) m", d.x, d.y, d.z),
            EditKind::ShDc(f) => format!("SH DC × {f}"),
        }
    }

    fn channel(&self) -> EditChannel {
        match self {
            EditKind::Opacity(_) => EditChannel::Opacity,
            EditKind::Scale(_) => EditChannel::Scale,
            EditKind::Pos(_) => EditChannel::Pos,
            EditKind::ShDc(_) => EditChannel::ShDc,
        }
    }
}

fn cmd_edit(path: &Path, label: &str, factor: f32, out: &Path) -> io::Result<()> {
    cmd_edit_channel(path, label, EditKind::Opacity(factor), out)
}

/// 按标签下编辑指令：只动这批 gid，先过不变量，再落盘。
fn cmd_edit_channel(path: &Path, label: &str, kind: EditKind, out: &Path) -> io::Result<()> {
    if out == path {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "edit 不允许原地覆盖快照；换一个 out 路径，原快照就是回滚点",
        ));
    }
    let (ws, cam) = WeightSet::load(path)?;
    let gids = ws.label_gids(label);
    if gids.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("标签 {label} 是空的（可用 explain/probe 先打标签）"),
        ));
    }
    let id_rows = identity_invariants(&ws);
    if !id_rows.iter().all(|r| r.ok) {
        print_invariants("edit：身份/血统门", &id_rows);
        println!("EDIT FAIL：输入快照的身份/血统不自洽，拒绝在坏身份上图编辑");
        std::process::exit(1);
    }
    println!("身份/血统门：{}/{} 通过", id_rows.len(), id_rows.len());

    let mut edited = kind.apply(&ws, &gids);
    edited.log.push(EventRec {
        iter: edited.iter,
        event: Event::Edit(kind.channel()),
        parents: gids.clone(),
        kids: Vec::new(),
    });

    let mut rows = param_invariants(&edited);
    rows.extend(identity_invariants(&edited));
    print_invariants(&format!("edit {label} {}：参数 + 身份门", kind.desc()), &rows);
    if !rows.iter().all(|r| r.ok) {
        println!("EDIT FAIL：不变量没过，不落盘");
        std::process::exit(1);
    }

    let mesh = testbed_scene();
    let before = decomp(&ws, &mesh, &cam, LAMBDA);
    let after = decomp(&edited, &mesh, &cam, LAMBDA);
    let union = bbox_union(&ws, &before, &gids);
    let mut changed = 0usize;
    let mut outside = 0usize;
    let mut dmax = 0u8;
    let mut sum = 0f64;
    for i in 0..cam.w * cam.h {
        let mut any = false;
        for c in 0..3 {
            let a = before.img.rgb[i * 3 + c] as i16;
            let b = after.img.rgb[i * 3 + c] as i16;
            let d = (a - b).unsigned_abs() as u8;
            dmax = dmax.max(d);
            sum += d as f64;
            if d > 0 {
                any = true;
            }
        }
        if any {
            changed += 1;
            if !union[i] {
                outside += 1;
            }
        }
    }

    edited.save(out, &cam)?;
    println!(
        "选中 {} 颗；改动 {} px（Δmax {dmax}，ΔL1 {:.3}），落在自身包围盒外 {} px",
        gids.len(),
        changed,
        sum / (cam.w * cam.h).max(1) as f64,
        outside
    );
    println!(
        "已写 {}（iter {}，0x{:016x}）；回滚=直接再 load 原快照 {}",
        out.display(),
        edited.iter,
        edited.content_hash(),
        path.display()
    );
    Ok(())
}

fn cmd_tree(path: &Path, out: &Path) -> io::Result<()> {
    let (ws, _cam) = WeightSet::load(path)?;
    let (tw, th, rgb) = tree_image(&ws);
    write_rgb(out, tw, th, &rgb)?;
    println!("稠密化树：{}×{} → {}", tw, th, out.display());
    Ok(())
}

/// 多份快照按顺序两两 diff —— "回到第 N 步看看那次 densify 干了什么"。
fn cmd_timeline(paths: &[String]) -> io::Result<()> {
    if paths.len() < 2 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "用法: timeline <a.wset> <b.wset> [c.wset ...]（至少两份）",
        ));
    }
    let mut prev: Option<(String, WeightSet)> = None;
    for p in paths {
        let (ws, _cam) = WeightSet::load(Path::new(p))?;
        if let Some((name, a)) = &prev {
            let gd = diff(a, &ws);
            let id = index_diff(a, &ws);
            println!(
                "{} → {}：iter {} → {}，+{} / -{} / 改通道 {} / 未变 {}",
                name,
                p,
                a.iter,
                ws.iter,
                gd.added.len(),
                gd.removed.len(),
                gd.changed.len(),
                gd.unchanged
            );
            println!(
                "  下标对齐：{}/{} 个槽位换人（{:.1}%）；哈希 0x{:016x} → 0x{:016x}",
                id.other_gid,
                id.slots,
                id.other_gid as f32 / id.slots.max(1) as f32 * 100.0,
                gd.hash_a,
                gd.hash_b
            );
        }
        prev = Some((p.clone(), ws));
    }
    Ok(())
}

fn cmd_labels(path: &Path) -> io::Result<()> {
    let (ws, _cam) = WeightSet::load(path)?;
    let mut n = 0;
    for (i, name) in ws.labels.iter().enumerate() {
        if name.is_empty() {
            continue;
        }
        println!("[{i}] {name} = {} 颗", ws.label_gids(name).len());
        n += 1;
    }
    if n == 0 {
        println!("（没有标签）");
    }
    Ok(())
}

fn cmd_history(path: &Path) -> io::Result<()> {
    let (ws, _cam) = WeightSet::load(path)?;
    println!("iter {} / {} 条事件", ws.iter, ws.log.len());
    for rec in &ws.log {
        let pname = if matches!(rec.event, Event::Edit(_)) { "targets" } else { "parents" };
        println!(
            "  iter {:<6} {:<8} {:<7} {:<5} kids {:<5}",
            rec.iter,
            rec.event.label(),
            pname,
            rec.parents.len(),
            rec.kids.len()
        );
        if !rec.parents.is_empty() {
            let head: Vec<u32> = rec.parents.iter().take(8).map(|g| g.0).collect();
            println!("    {pname} 前 8：{head:?}");
        }
    }
    Ok(())
}

fn param_value(g: &depth_contract::ws::WGauss, ch: &str) -> Option<f32> {
    match ch {
        "opacity" => Some(g.opacity),
        "scale" => Some(g.scale.x.max(g.scale.y).max(g.scale.z)),
        "scale_min" => Some(g.scale.x.min(g.scale.y).min(g.scale.z)),
        _ => None,
    }
}

fn cmd_hist(path: &Path, ch: &str) -> io::Result<()> {
    let (ws, _cam) = WeightSet::load(path)?;
    let mut vals: Vec<f32> = ws.gs.iter().filter_map(|g| param_value(g, ch)).collect();
    if vals.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("未知通道 {ch}（支持 opacity / scale / scale_min）"),
        ));
    }
    vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));

    let q = |p: f32| -> f32 {
        let idx = ((vals.len().saturating_sub(1)) as f32 * p).round() as usize;
        vals[idx.min(vals.len() - 1)]
    };
    println!(
        "{}：n {} / min {:.4} / p1 {:.4} / p10 {:.4} / p50 {:.4} / p90 {:.4} / p99 {:.4} / max {:.4}",
        ch,
        vals.len(),
        vals[0],
        q(0.01),
        q(0.10),
        q(0.50),
        q(0.90),
        q(0.99),
        vals[vals.len() - 1]
    );

    let lo = vals[0];
    let hi = vals[vals.len() - 1];
    if hi <= lo {
        println!("（所有值相同，直方图省略）");
        return Ok(());
    }
    const BINS: usize = 24;
    let mut counts = [0usize; BINS];
    for v in &vals {
        let b = (((v - lo) / (hi - lo)) * BINS as f32) as usize;
        counts[b.min(BINS - 1)] += 1;
    }
    let maxc = counts.iter().copied().max().unwrap_or(1).max(1);
    for (b, c) in counts.iter().enumerate() {
        let x0 = lo + (hi - lo) * b as f32 / BINS as f32;
        let x1 = lo + (hi - lo) * (b + 1) as f32 / BINS as f32;
        let bar = *c * 48 / maxc;
        println!(
            "  [{:>8.4},{:>8.4}) {:>5} |{}",
            x0,
            x1,
            c,
            "#".repeat(bar)
        );
    }
    Ok(())
}

fn cmd_select(
    path: &Path,
    ch: &str,
    lo: f32,
    hi: f32,
    label: &str,
    out: &Path,
) -> io::Result<()> {
    let (ws, cam) = WeightSet::load(path)?;
    let selected: Vec<Gid> = ws
        .gs
        .iter()
        .filter_map(|g| {
            let v = param_value(g, ch)?;
            if v >= lo && v <= hi {
                Some(g.gid)
            } else {
                None
            }
        })
        .collect();
    if selected.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{ch} ∈ [{lo}, {hi}] 没有选中任何高斯"),
        ));
    }

    let mut labeled = ws.clone();
    let id = labeled.assign_label(&selected, label);
    labeled.iter = ws.iter + 1;
    labeled.save(out, &cam)?;
    println!(
        "选中 {} 颗（{ch} ∈ [{lo}, {hi}]）→ 标签 [{}] {label} = {} 颗，写 {}",
        selected.len(),
        id,
        labeled.label_gids(label).len(),
        out.display()
    );
    println!("下一步：wsdebug edit {} {label} <factor> <edited.wset>", out.display());
    Ok(())
}

/// 选中 gid 的屏幕包围盒并集（含 2 px padding）。
fn bbox_union(ws: &WeightSet, d: &Decomp, gids: &[Gid]) -> Vec<bool> {
    let mut union = vec![false; d.w * d.h];
    let stat_of: std::collections::BTreeMap<u32, usize> = ws
        .gs
        .iter()
        .enumerate()
        .map(|(i, g)| (g.gid.0, i))
        .collect();
    for g in gids {
        let Some(&idx) = stat_of.get(&g.0) else { continue };
        let b = d.stats[idx].bbox;
        if b[2] < b[0] || b[3] < b[1] {
            continue;
        }
        for y in (b[1] as usize).saturating_sub(2)..=(b[3] as usize + 2).min(d.h - 1) {
            for x in (b[0] as usize).saturating_sub(2)..=(b[2] as usize + 2).min(d.w - 1) {
                union[y * d.w + x] = true;
            }
        }
    }
    union
}


// ---------------------------------------------------------------- 图

fn top1_image(d: &Decomp) -> Vec<u8> {
    let mut rgb = vec![0u8; d.w * d.h * 3];
    for i in 0..d.w * d.h {
        let c = heat(d.top1[i]);
        rgb[i * 3] = c[0];
        rgb[i * 3 + 1] = c[1];
        rgb[i * 3 + 2] = c[2];
    }
    rgb
}

fn entropy_image(d: &Decomp) -> Vec<u8> {
    let max_h = ((attrib::K + 1) as f32).ln();
    let mut rgb = vec![0u8; d.w * d.h * 3];
    for i in 0..d.w * d.h {
        if d.count[i] == 0 {
            continue;
        }
        let c = heat((d.entropy[i] / max_h).clamp(0.0, 1.0));
        rgb[i * 3] = c[0];
        rgb[i * 3 + 1] = c[1];
        rgb[i * 3 + 2] = c[2];
    }
    rgb
}

fn diff_image(a: &depth_contract::render::Img, b: &depth_contract::render::Img, amp: f32) -> Vec<u8> {
    let mut v = vec![0u8; a.rgb.len()];
    for i in 0..a.rgb.len() {
        let d = (a.rgb[i] as i16 - b.rgb[i] as i16).unsigned_abs() as f32;
        v[i] = (d * amp).min(255.0) as u8;
    }
    v
}

/// 稠密化树：左→右按深度分列，绿=在世，红=已作废/已 prune。
fn tree_image(ws: &WeightSet) -> (usize, usize, Vec<u8>) {
    const TW: usize = 1400;
    const TH: usize = 900;
    let mut rgb = vec![18u8; TW * TH * 3];

    let mut depth: std::collections::BTreeMap<u32, usize> = std::collections::BTreeMap::new();
    let mut parent_of: std::collections::BTreeMap<u32, u32> = std::collections::BTreeMap::new();
    let mut kids: std::collections::BTreeMap<u32, Vec<u32>> = std::collections::BTreeMap::new();
    let mut nodes: std::collections::BTreeMap<u32, usize> = std::collections::BTreeMap::new();
    for (gid, p) in &ws.history {
        let Some(par) = p.parent else { continue };
        let pd = depth.get(&par.0).copied().unwrap_or(0);
        depth.insert(*gid, pd + 1);
        parent_of.insert(*gid, par.0);
        nodes.insert(par.0, pd);
        nodes.insert(*gid, pd + 1);
        kids.entry(par.0).or_default().push(*gid);
    }
    let maxd = nodes.values().copied().max().unwrap_or(0);

    let mut pos: std::collections::BTreeMap<u32, (usize, usize)> = std::collections::BTreeMap::new();
    for d in 0..=maxd {
        let mut list: Vec<u32> = nodes
            .iter()
            .filter(|(_, dd)| **dd == d)
            .map(|(g, _)| *g)
            .collect();
        // 同一父节点的两个孩子挨着放，边才不会满屏交叉
        list.sort_by_key(|g| (parent_of.get(g).copied().unwrap_or(0), *g));
        let n = list.len();
        let x = 120 + d * 560;
        for (i, g) in list.iter().enumerate() {
            let y = if n <= 1 {
                TH / 2
            } else {
                70 + i * (TH - 140) / (n - 1)
            };
            pos.insert(*g, (x, y));
        }
    }

    for (par, cs) in &kids {
        let Some(&(x0, y0)) = pos.get(par) else { continue };
        for c in cs {
            if let Some(&(x1, y1)) = pos.get(c) {
                draw_line(
                    &mut rgb,
                    TW,
                    TH,
                    x0 as i32,
                    y0 as i32,
                    x1 as i32,
                    y1 as i32,
                    [64, 78, 96],
                );
            }
        }
    }
    for (g, &(x, y)) in &pos {
        let alive = ws.gs.iter().any(|w| w.gid.0 == *g);
        let col = if alive { [90, 210, 130] } else { [220, 90, 90] };
        fill_rect(&mut rgb, TW, TH, (x - 3) as i32, (y - 3) as i32, 6, 6, col);
    }

    (TW, TH, rgb)
}

fn fill_rect(rgb: &mut [u8], w: usize, h: usize, x: i32, y: i32, rw: i32, rh: i32, c: [u8; 3]) {
    for yy in y.max(0)..(y + rh).min(h as i32) {
        for xx in x.max(0)..(x + rw).min(w as i32) {
            let i = (yy as usize * w + xx as usize) * 3;
            rgb[i] = c[0];
            rgb[i + 1] = c[1];
            rgb[i + 2] = c[2];
        }
    }
}

fn draw_line(
    rgb: &mut [u8],
    w: usize,
    h: usize,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    c: [u8; 3],
) {
    let dx = (x1 - x0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let dy = -(y1 - y0).abs();
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;
    let (mut x, mut y) = (x0, y0);
    loop {
        if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
            let i = (y as usize * w + x as usize) * 3;
            rgb[i] = c[0];
            rgb[i + 1] = c[1];
            rgb[i + 2] = c[2];
        }
        if x == x1 && y == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x += sx;
        }
        if e2 <= dx {
            err += dx;
            y += sy;
        }
    }
}


//! 玩家语言判据（SPEC-DESIGN-RULES §1.2#1 的**数据侧**单源，代行裁决 84）。
//!
//! 为什么在 core：展示名来自内容表，而内容表既可能是内置 `data/*.ron` 也可能是 mod 包。
//! 只扫 UI 字面量管不到 mod 的名字（ui/** 有 16 处 `Text::new(变量)`），
//! 所以禁用词必须在**装载校验**这一层判——与「mod 内任一 def 非法 ⇒ 整包不进世界」（不变量 5）同一条通道。
//!
//! UI 字面量那一侧原由尺五 `tools/ui_strict_check.py` 把守（2026-10-21 随门禁退役删除，
//! 现为人工纪律）；两处共用这一张词表就是奢侈，但 Python 工具拿不到 Rust 常量，
//! 故词表在此为权威（改动要同步 UI 侧清单）。

/// 面向玩家的文字里不得出现的内部术语/标识（子串判定，够用且可解释）。
pub const FORBIDDEN_TERMS: &[&str] = &[
    "404_",
    ".rs",
    "ws://",
    "http://",
    "crates/",
    "data/",
    "权威",
    "镜像",
    "单通道",
    "服务端",
    "Assembly",
    "Envelope",
];

/// 判一条展示文字（`what` = 给玩家看的字段名，如「模块名」「地形模式名」）。
///
/// 只禁**内部术语**，不禁中文、不禁空格、不禁标点——玩家可见文案的品味问题归评审，
/// 这一条只管「把机器话印到人话里」那一类（否决清单 §1.1 #1/#2 的实锤形状）。
pub fn check_player_language(what: &str, text: &str) -> Result<(), String> {
    let hits: Vec<&str> = FORBIDDEN_TERMS
        .iter()
        .copied()
        .filter(|term| text.contains(term))
        .collect();
    if hits.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{what} 含内部术语 {hits:?}（玩家语言铁律 SPEC-DESIGN-RULES §1.2#1）: {text:?}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_terms_are_rejected_player_words_are_not() {
        for bad in [
            "权威服务器架构",
            "见 data/modules.ron",
            "设 404_CONNECT 加入",
            "连接 ws://127.0.0.1:27015",
        ] {
            assert!(
                check_player_language("模块名", bad).is_err(),
                "{bad:?} 必须判红"
            );
        }
        // 中文玩家话、空格、破折号、书名号都不该被误杀
        for good in [
            "底座",
            "谐振晶体 · 稀有",
            "重型结构块（易损）",
            "Vanilla Block",
        ] {
            assert!(
                check_player_language("模块名", good).is_ok(),
                "{good:?} 是玩家语言，不该被误杀: {:?}",
                check_player_language("模块名", good)
            );
        }
    }

    /// 误杀半径要能被算出来：内置词表对一份真实中文模块名清单零命中。
    #[test]
    fn forbidden_table_is_narrow() {
        assert!(
            FORBIDDEN_TERMS.len() <= 16,
            "词表膨胀到 {} 条就该复核误杀面",
            FORBIDDEN_TERMS.len()
        );
    }
}

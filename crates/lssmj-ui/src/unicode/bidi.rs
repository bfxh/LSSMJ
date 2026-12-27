//! Simplified bidirectional (bidi) run decomposition for Unicode text.
//!
//! This module implements a deliberately small subset of UAX#9 that is enough
//! to display and edit mixed left-to-right / right-to-left text in one
//! paragraph line:
//!
//! * every character is classified as strong right-to-left (Hebrew, Arabic,
//!   Syriac, Thaana, N'Ko, presentation forms, ...), strong left-to-right
//!   (any other alphabetic character, including Latin, Greek, Cyrillic, CJK),
//!   a number (ASCII and Arabic-Indic digits), or neutral (whitespace,
//!   punctuation, symbols);
//! * the paragraph base direction is the direction of the first strong
//!   character ([`bidi_base_direction`]), defaulting to left-to-right;
//! * runs of neutral characters between two non-neutral characters of the
//!   same effective direction take that direction, otherwise the paragraph
//!   base direction. Numbers count as left-to-right for this neutral
//!   resolution, so digits separated only by spaces or punctuation stay in
//!   one left-to-right run;
//! * numbers keep left-to-right glyph order and merge with adjacent
//!   left-to-right runs;
//! * the paragraph is split into maximal same-direction runs. In a
//!   left-to-right paragraph the runs keep their logical order; in a
//!   right-to-left paragraph the run order is reversed. Each run's own
//!   writing direction is reported so callers can shape and draw it
//!   accordingly.
//!
//! This is **not** full UAX#9: there is no explicit embedding/override
//! handling, no weak-type rules beyond numbers, no paired-bracket resolution,
//! no mirroring of bracket glyphs and no line-level reordering inside a
//! wrapped fragment. Tests and callers should treat it as a small,
//! deterministic approximation that makes mixed Latin/Hebrew/Arabic/digit
//! text display and edit in a plausible, testable way.

use std::ops::Range;

/// Writing direction of a bidi run or paragraph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BidiDirection {
    /// Left-to-right.
    Ltr,
    /// Right-to-left.
    Rtl,
}

/// One directional run of a paragraph line.
///
/// `range` is a byte range in the source string and always lies on UTF-8
/// character boundaries. [`layout_bidi_runs`] returns runs in visual
/// left-to-right order; the crate-internal helpers can also produce logical
/// order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BidiRun {
    /// Byte range of the run in the source text.
    pub range: Range<usize>,
    /// Writing direction of the run.
    pub direction: BidiDirection,
}

/// Coarse bidi character class used by the simplified algorithm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    /// Strong left-to-right (any alphabetic character outside RTL scripts).
    L,
    /// Strong right-to-left.
    R,
    /// A number (ASCII or Arabic-Indic digit): displayed left-to-right and
    /// treated like `L` when resolving adjacent neutrals.
    N,
    /// Whitespace, punctuation, symbols and other neutral characters.
    Neutral,
}

/// Whether `ch` belongs to a script written right-to-left.
fn is_rtl_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0590..=0x05FF // Hebrew
            | 0x0600..=0x06FF // Arabic
            | 0x0700..=0x074F // Syriac
            | 0x0750..=0x077F // Arabic Supplement
            | 0x0780..=0x07BF // Thaana
            | 0x07C0..=0x07FF // NKo
            | 0x0800..=0x083F // Samaritan
            | 0x0840..=0x085F // Mandaic
            | 0x0860..=0x086F // Syriac Supplement
            | 0x0870..=0x089F // Arabic Extended-B
            | 0x08A0..=0x08FF // Arabic Extended-A
            | 0xFB1D..=0xFB4F // Hebrew presentation forms
            | 0xFB50..=0xFDFF // Arabic Presentation Forms-A
            | 0xFE70..=0xFEFF // Arabic Presentation Forms-B
            | 0x10800..=0x10FFF // Ancient RTL scripts
            | 0x1E800..=0x1EFFF // Adlam, Arabic mathematical, ...
    )
}

/// Whether `ch` is a decimal digit that is laid out left-to-right.
fn is_number_char(ch: char) -> bool {
    ch.is_ascii_digit() || matches!(ch as u32, 0x0660..=0x0669 | 0x06F0..=0x06F9)
}

/// Whether `ch` is a numeric separator that stays inside a number when it
/// sits between two digits (`.` `,` `:` and the Arabic decimal/thousands
/// separators).
fn is_number_separator(ch: char) -> bool {
    matches!(ch, '.' | ',' | ':' | '\u{066B}' | '\u{066C}')
}

/// Combining marks and directional format controls that inherit the class of
/// the preceding character instead of forming runs of their own.
fn is_transparent(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0300..=0x036F // Combining Diacritical Marks
            | 0x1AB0..=0x1AFF // Combining Diacritical Marks Extended
            | 0x1DC0..=0x1DFF // Combining Diacritical Marks Supplement
            | 0x200B..=0x200F // Zero-width space/joiners and LRM/RLM
            | 0x202A..=0x202E // Bidi embedding controls
            | 0x2066..=0x2069 // Bidi isolate controls
            | 0x20D0..=0x20FF // Combining marks for symbols
            | 0xFE20..=0xFE2F // Combining Half Marks
            | 0xFEFF // Zero-width no-break space
    )
}

/// Strong/weak class of a single character before neutral resolution.
fn raw_class(ch: char) -> Class {
    // Digits come first: Arabic-Indic digits live inside the Arabic block but
    // are numbers, not right-to-left letters.
    if is_number_char(ch) {
        Class::N
    } else if is_number_separator(ch) {
        Class::Neutral
    } else if is_rtl_char(ch) {
        Class::R
    } else if ch.is_alphabetic() {
        Class::L
    } else {
        Class::Neutral
    }
}

/// Paragraph base direction: the direction of the first strong character,
/// left-to-right when there is none.
pub fn bidi_base_direction(text: &str) -> BidiDirection {
    base_direction_chars(text.chars())
}

/// Paragraph base direction from an iterator of characters.
pub(crate) fn base_direction_chars(chars: impl Iterator<Item = char>) -> BidiDirection {
    for ch in chars {
        if is_transparent(ch) {
            continue;
        }
        match raw_class(ch) {
            Class::R => return BidiDirection::Rtl,
            Class::L => return BidiDirection::Ltr,
            Class::N | Class::Neutral => {}
        }
    }
    BidiDirection::Ltr
}

/// Splits one paragraph line into directional runs in **visual left-to-right
/// order**, using the simplified rules described in the [module
/// documentation](self).
///
/// The paragraph base direction is computed with [`bidi_base_direction`]. A
/// pure Latin line yields one left-to-right run spanning the whole text; a
/// pure Hebrew/Arabic line yields one right-to-left run spanning the whole
/// text. For mixed text the returned runs partition the input: their ranges
/// are disjoint, cover `0..text.len()` and are UTF-8 character boundaries.
/// Runs of a left-to-right paragraph appear in logical order; runs of a
/// right-to-left paragraph appear in reverse logical order so callers can
/// place them left-to-right sequentially. Digits (including Arabic-Indic
/// digits) stay in left-to-right runs and keep their logical digit order.
pub fn layout_bidi_runs(text: &str) -> Vec<BidiRun> {
    let base = bidi_base_direction(text);
    visual_runs(text, base)
}

/// Logical-order directional runs for `text` under an explicit paragraph
/// `base` direction.
pub(crate) fn logical_runs(text: &str, base: BidiDirection) -> Vec<BidiRun> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let n = chars.len();
    if n == 0 {
        return Vec::new();
    }
    // 1. Classify characters; transparent marks inherit the previous class.
    let mut classes: Vec<Class> = Vec::with_capacity(n);
    let mut previous = Class::Neutral;
    for &(_, ch) in &chars {
        if is_transparent(ch) {
            classes.push(previous);
        } else {
            let class = raw_class(ch);
            previous = class;
            classes.push(class);
        }
    }
    // 2. Numeric separators between two digits stay part of the number.
    if n >= 3 {
        for i in 1..n - 1 {
            if classes[i] == Class::Neutral
                && is_number_separator(chars[i].1)
                && classes[i - 1] == Class::N
                && classes[i + 1] == Class::N
            {
                classes[i] = Class::N;
            }
        }
    }
    // 3. Resolve neutral runs (N1/N2 simplified). Numbers are laid out
    //    left-to-right, so they count as L for this resolution: digits kept
    //    apart only by neutrals stay in one LTR run, while a neutral between
    //    RTL text and a number takes the paragraph base direction.
    let base_class = match base {
        BidiDirection::Ltr => Class::L,
        BidiDirection::Rtl => Class::R,
    };
    let effective = |class: Class| match class {
        Class::N => Class::L,
        other => other,
    };
    let mut resolved = classes.clone();
    let mut i = 0;
    while i < n {
        if classes[i] != Class::Neutral {
            i += 1;
            continue;
        }
        let start = i;
        while i < n && classes[i] == Class::Neutral {
            i += 1;
        }
        let end = i;
        let left = if start == 0 {
            base_class
        } else {
            effective(classes[start - 1])
        };
        let right = if end == n {
            base_class
        } else {
            effective(classes[end])
        };
        let target = if left == right { left } else { base_class };
        let replacement = if target == Class::R {
            Class::R
        } else {
            Class::L
        };
        for class in &mut resolved[start..end] {
            *class = replacement;
        }
    }
    // 4. Merge consecutive characters with the same direction. Numbers and
    //    resolved left neutrals are LTR-direction runs, so they merge with
    //    adjacent Latin runs.
    let direction_of = |class: Class| match class {
        Class::R => BidiDirection::Rtl,
        Class::L | Class::N | Class::Neutral => BidiDirection::Ltr,
    };
    let mut runs = Vec::new();
    let mut run_start = 0usize;
    let mut run_direction = direction_of(resolved[0]);
    for index in 1..n {
        let direction = direction_of(resolved[index]);
        if direction != run_direction {
            runs.push(BidiRun {
                range: chars[run_start].0..chars[index].0,
                direction: run_direction,
            });
            run_start = index;
            run_direction = direction;
        }
    }
    runs.push(BidiRun {
        range: chars[run_start].0..text.len(),
        direction: run_direction,
    });
    runs
}

/// Visual left-to-right runs for `text` under an explicit paragraph `base`
/// direction: logical runs, reversed as a sequence when the base is RTL.
pub(crate) fn visual_runs(text: &str, base: BidiDirection) -> Vec<BidiRun> {
    let mut runs = logical_runs(text, base);
    if base == BidiDirection::Rtl {
        runs.reverse();
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ranges(text: &str, runs: &[BidiRun]) -> Vec<(String, BidiDirection)> {
        runs.iter()
            .map(|run| (text[run.range.clone()].to_owned(), run.direction))
            .collect()
    }

    #[test]
    fn pure_lines_are_single_runs() {
        assert_eq!(bidi_base_direction("abc"), BidiDirection::Ltr);
        assert_eq!(bidi_base_direction("אבג"), BidiDirection::Rtl);
        assert_eq!(bidi_base_direction("123"), BidiDirection::Ltr);
        assert_eq!(
            ranges("abc", &layout_bidi_runs("abc")),
            vec![("abc".to_owned(), BidiDirection::Ltr)]
        );
        assert_eq!(
            ranges("אבג", &layout_bidi_runs("אבג")),
            vec![("אבג".to_owned(), BidiDirection::Rtl)]
        );
    }

    #[test]
    fn mixed_ltr_rtl_ltr_and_rtl_base_with_digits() {
        let text = "abc אבג def";
        let runs = layout_bidi_runs(text);
        assert_eq!(
            ranges(text, &runs),
            vec![
                ("abc ".to_owned(), BidiDirection::Ltr),
                ("אבג".to_owned(), BidiDirection::Rtl),
                (" def".to_owned(), BidiDirection::Ltr),
            ]
        );
        assert!(runs.iter().all(|run| run.range.end <= text.len()));

        let rtl = "אבג abc";
        assert_eq!(bidi_base_direction(rtl), BidiDirection::Rtl);
        assert_eq!(
            ranges(rtl, &layout_bidi_runs(rtl)),
            vec![
                ("abc".to_owned(), BidiDirection::Ltr),
                ("אבג ".to_owned(), BidiDirection::Rtl),
            ]
        );

        let digits = "אבג 123";
        assert_eq!(
            ranges(digits, &layout_bidi_runs(digits)),
            vec![
                ("123".to_owned(), BidiDirection::Ltr),
                ("אבג ".to_owned(), BidiDirection::Rtl),
            ]
        );

        let arabic = "رقم ١٢٣";
        assert_eq!(bidi_base_direction(arabic), BidiDirection::Rtl);
        assert_eq!(
            ranges(arabic, &layout_bidi_runs(arabic)),
            vec![
                ("١٢٣".to_owned(), BidiDirection::Ltr),
                ("رقم ".to_owned(), BidiDirection::Rtl),
            ]
        );
    }
}

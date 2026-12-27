//! Single-axis layout helpers.
//!
//! Layouts only compute rectangles; widgets always take explicit rectangles.
//! There is no constraint solver, wrapping, clipping or scrolling: items are
//! placed one after another along one axis and may overflow the container.

use crate::Theme;

/// Horizontal alignment for text helpers such as [`crate::Ui::label_aligned`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    /// Align to the left edge, inside theme padding.
    Left,
    /// Center horizontally in the rectangle.
    Center,
    /// Align to the right edge, inside theme padding.
    Right,
}

/// Vertical stack layout inside a rectangle.
///
/// The container is inset by [`Theme::padding`] on every side and consecutive
/// items are separated by [`Theme::gap`] pixels.
#[derive(Clone, Copy, Debug)]
pub struct ColumnLayout {
    inner: [f32; 4],
    cursor: f32,
    gap: f32,
}

impl ColumnLayout {
    /// Creates a column inside `rect` using the padding and gap of `theme`.
    pub fn new(rect: [f32; 4], theme: &Theme) -> Self {
        let padding = theme.padding;
        Self {
            inner: [
                rect[0] + padding,
                rect[1] + padding,
                (rect[2] - padding * 2.0).max(0.0),
                (rect[3] - padding * 2.0).max(0.0),
            ],
            cursor: rect[1] + padding,
            gap: theme.gap,
        }
    }

    /// Returns the next item rectangle of `height` and advances the cursor.
    ///
    /// Negative heights are treated as zero. Items can overflow the container;
    /// there is no clamping.
    pub fn next(&mut self, height: f32) -> [f32; 4] {
        let height = height.max(0.0);
        let rect = [self.inner[0], self.cursor, self.inner[2], height];
        self.cursor += height + self.gap;
        rect
    }

    /// Returns a rectangle filling the remaining height and consumes it.
    ///
    /// Returns an empty rectangle when the container is already consumed.
    pub fn next_stretch(&mut self) -> [f32; 4] {
        let height = (self.inner[1] + self.inner[3] - self.cursor).max(0.0);
        let rect = [self.inner[0], self.cursor, self.inner[2], height];
        self.cursor += height;
        rect
    }

    /// Rectangle covering the unconsumed space; empty when fully consumed.
    pub fn remaining(&self) -> [f32; 4] {
        let height = (self.inner[1] + self.inner[3] - self.cursor).max(0.0);
        [self.inner[0], self.cursor, self.inner[2], height]
    }
}

/// Horizontal row layout inside a rectangle.
///
/// The container is inset by [`Theme::padding`] on every side and consecutive
/// items are separated by [`Theme::gap`] pixels.
#[derive(Clone, Copy, Debug)]
pub struct RowLayout {
    inner: [f32; 4],
    cursor: f32,
    gap: f32,
}

impl RowLayout {
    /// Creates a row inside `rect` using the padding and gap of `theme`.
    pub fn new(rect: [f32; 4], theme: &Theme) -> Self {
        let padding = theme.padding;
        Self {
            inner: [
                rect[0] + padding,
                rect[1] + padding,
                (rect[2] - padding * 2.0).max(0.0),
                (rect[3] - padding * 2.0).max(0.0),
            ],
            cursor: rect[0] + padding,
            gap: theme.gap,
        }
    }

    /// Returns the next item rectangle of `width` and advances the cursor.
    ///
    /// Negative widths are treated as zero. Items can overflow the container;
    /// there is no clamping.
    pub fn next(&mut self, width: f32) -> [f32; 4] {
        let width = width.max(0.0);
        let rect = [self.cursor, self.inner[1], width, self.inner[3]];
        self.cursor += width + self.gap;
        rect
    }

    /// Returns a rectangle filling the remaining width and consumes it.
    ///
    /// Returns an empty rectangle when the container is already consumed.
    pub fn next_stretch(&mut self) -> [f32; 4] {
        let width = (self.inner[0] + self.inner[2] - self.cursor).max(0.0);
        let rect = [self.cursor, self.inner[1], width, self.inner[3]];
        self.cursor += width;
        rect
    }

    /// Rectangle covering the unconsumed space; empty when fully consumed.
    pub fn remaining(&self) -> [f32; 4] {
        let width = (self.inner[0] + self.inner[2] - self.cursor).max(0.0);
        [self.cursor, self.inner[1], width, self.inner[3]]
    }
}

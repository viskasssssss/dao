//! Code folding.
//!
//! Folding is **off by default**. When enabled without an override, the core
//! computes indentation-based regions (tabs/spaces) — the "default
//! implementation" that works with just tabs.
//!
//! The API is provider-friendly: a plugin (e.g. a future LSP integration) can
//! call `dao.folding.set_ranges(...)` to install its own regions (say, based on
//! `{}` or LSP folding ranges) and `dao.folding.use_builtin()` to fall back to
//! the indentation provider.
//!
//! `scroll` in the core is a *display* row, so folded lines are skipped when
//! scrolling and rendering.

use std::collections::HashSet;

use crate::buffer::Buffer;
use crate::core::Core;

/// An inclusive line range that can be collapsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoldRegion {
    pub start: usize,
    pub end: usize,
}

pub struct Folding {
    /// Whether folding is active at all.
    pub enabled: bool,
    /// Plugin-provided regions. `None` means use the built-in indentation provider.
    pub custom: Option<Vec<FoldRegion>>,
    /// The effective regions (recomputed when dirty).
    pub regions: Vec<FoldRegion>,
    /// Start rows of collapsed regions.
    pub folded: HashSet<usize>,
    /// Whether `regions` needs recomputing.
    pub dirty: bool,
}

impl Folding {
    pub fn new() -> Self {
        Folding {
            enabled: false,
            custom: None,
            regions: Vec::new(),
            folded: HashSet::new(),
            dirty: true,
        }
    }
}

impl Default for Folding {
    fn default() -> Self {
        Self::new()
    }
}

impl Core {
    /// Recompute fold regions if needed.
    pub fn ensure_folds(&mut self) {
        if !self.folding.dirty {
            return;
        }
        self.folding.dirty = false;

        if !self.folding.enabled {
            self.folding.regions.clear();
            self.folding.folded.clear();
            return;
        }

        let regions = match &self.folding.custom {
            Some(custom) => custom.clone(),
            None => compute_tab_folds(&self.buffer),
        };

        let line_count = self.buffer.line_count();
        let mut regions: Vec<FoldRegion> = regions
            .into_iter()
            .filter(|r| r.start < r.end && r.end < line_count)
            .collect();
        regions.sort_by_key(|r| r.start);
        regions.dedup_by_key(|r| r.start);
        self.folding.regions = regions;

        let valid: HashSet<usize> = self.folding.regions.iter().map(|r| r.start).collect();
        self.folding.folded.retain(|start| valid.contains(start));
    }

    pub fn invalidate_folds(&mut self) {
        self.folding.dirty = true;
    }

    pub fn set_folding_enabled(&mut self, enabled: bool) {
        self.folding.enabled = enabled;
        self.folding.dirty = true;
        self.unfold_for_cursor();
        self.clamp_scroll();
    }

    /// Install plugin-provided fold regions (0-based, inclusive).
    pub fn set_fold_ranges(&mut self, ranges: Vec<FoldRegion>) {
        self.folding.custom = Some(ranges);
        self.folding.enabled = true;
        self.folding.dirty = true;
        self.unfold_for_cursor();
        self.clamp_scroll();
    }

    /// Fall back to the built-in indentation provider.
    pub fn use_builtin_folds(&mut self) {
        self.folding.custom = None;
        self.folding.dirty = true;
        self.unfold_for_cursor();
        self.clamp_scroll();
    }

    pub fn fold_regions(&mut self) -> Vec<FoldRegion> {
        self.ensure_folds();
        self.folding.regions.clone()
    }

    pub fn is_fold_start(&mut self, row: usize) -> bool {
        self.ensure_folds();
        self.folding.regions.iter().any(|r| r.start == row)
    }

    pub fn is_folded(&mut self, start: usize) -> bool {
        self.ensure_folds();
        self.folding.folded.contains(&start)
    }

    /// Whether `row` is hidden by any collapsed region.
    pub fn is_hidden(&mut self, row: usize) -> bool {
        self.ensure_folds();
        let folded = &self.folding.folded;
        self.folding
            .regions
            .iter()
            .any(|r| folded.contains(&r.start) && r.start < row && row <= r.end)
    }

    /// The innermost fold region containing `row`.
    pub fn fold_region_at(&mut self, row: usize) -> Option<FoldRegion> {
        self.ensure_folds();
        self.folding
            .regions
            .iter()
            .filter(|r| r.start <= row && row <= r.end)
            .max_by_key(|r| r.start)
            .cloned()
    }

    pub fn visible_rows(&mut self) -> Vec<usize> {
        self.ensure_folds();
        let count = self.buffer.line_count();
        let mut rows = Vec::with_capacity(count);
        for row in 0..count {
            if !self.is_hidden(row) {
                rows.push(row);
            }
        }
        rows
    }

    pub fn visible_count(&mut self) -> usize {
        self.ensure_folds();
        let count = self.buffer.line_count();
        let mut visible = 0;
        for row in 0..count {
            if !self.is_hidden(row) {
                visible += 1;
            }
        }
        visible
    }

    pub fn display_row_of(&mut self, buffer_row: usize) -> Option<usize> {
        self.ensure_folds();
        if self.is_hidden(buffer_row) {
            return None;
        }
        let mut display = 0;
        for row in 0..buffer_row {
            if !self.is_hidden(row) {
                display += 1;
            }
        }
        Some(display)
    }

    pub fn buffer_row_at(&mut self, display_row: usize) -> Option<usize> {
        self.ensure_folds();
        let mut display = 0;
        for row in 0..self.buffer.line_count() {
            if self.is_hidden(row) {
                continue;
            }
            if display == display_row {
                return Some(row);
            }
            display += 1;
        }
        None
    }

    /// Toggle the fold containing `row`.
    pub fn toggle_fold_at(&mut self, row: usize) -> bool {
        self.ensure_folds();
        let Some(region) = self.fold_region_at(row) else {
            return false;
        };
        if self.folding.folded.contains(&region.start) {
            self.folding.folded.remove(&region.start);
        } else {
            self.folding.folded.insert(region.start);
            // Keep the primary cursor out of a freshly collapsed region.
            if self.is_hidden(self.buffer.row) {
                self.cursors[0] = crate::core::Cursor::collapsed(region.start, 0);
                self.sync_primary();
            }
        }
        self.clamp_scroll();
        true
    }

    /// Unfold any region hiding the primary cursor.
    pub fn unfold_for_cursor(&mut self) {
        let row = self.buffer.row;
        self.unfold_row(row);
    }

    pub fn unfold_row(&mut self, row: usize) {
        self.ensure_folds();
        while self.is_hidden(row) {
            let Some(region) = self.fold_region_at(row) else {
                break;
            };
            self.folding.folded.remove(&region.start);
        }
    }

    /// Clamp the display scroll offset to the visible line count.
    pub fn clamp_scroll(&mut self) {
        self.ensure_folds();
        let max = self.visible_count().saturating_sub(self.text_height());
        if self.scroll > max {
            self.scroll = max;
        }
    }

    /// Set the display scroll offset (used by the wheel and DScript).
    pub fn set_scroll(&mut self, display: i64) {
        self.ensure_folds();
        let max = self.visible_count().saturating_sub(self.text_height()) as i64;
        self.scroll = display.clamp(0, max) as usize;
    }

    /// Scroll so a buffer row is at the top, unfolding it if necessary.
    pub fn scroll_to_buffer_row(&mut self, row: usize) {
        let row = row.min(self.buffer.line_count().saturating_sub(1));
        self.unfold_row(row);
        if let Some(display) = self.display_row_of(row) {
            self.scroll = display;
        }
        self.clamp_scroll();
    }
}

/// Indentation-based folding: a line opens a region when the next non-empty
/// line is more indented. Blank lines are absorbed into the region.
fn compute_tab_folds(buffer: &Buffer) -> Vec<FoldRegion> {
    let count = buffer.line_count();
    let mut regions = Vec::new();

    for start in 0..count {
        let line = buffer.line_or_empty(start);
        if line.trim().is_empty() {
            continue;
        }
        let indent = indent_level(line);

        let mut next = start + 1;
        while next < count && buffer.line_or_empty(next).trim().is_empty() {
            next += 1;
        }
        if next >= count || indent_level(buffer.line_or_empty(next)) <= indent {
            continue;
        }

        let mut end = next;
        let mut row = next;
        while row < count {
            let candidate = buffer.line_or_empty(row);
            if !candidate.trim().is_empty() && indent_level(candidate) <= indent {
                break;
            }
            if !candidate.trim().is_empty() {
                end = row;
            }
            row += 1;
        }

        if end > start {
            regions.push(FoldRegion { start, end });
        }
    }

    regions
}

fn indent_level(line: &str) -> usize {
    line.chars().take_while(|c| *c == ' ' || *c == '\t').count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Core;

    fn core_with(text: &str) -> Core {
        let mut buffer = Buffer::empty();
        buffer.insert_str(text);
        Core::new(buffer)
    }

    #[test]
    fn folding_is_off_by_default() {
        let mut core = core_with("a\n\tb\n\tc\nd");
        assert!(core.visible_rows().len() == 4);
        assert!(!core.folding.enabled);
    }

    #[test]
    fn tab_folds_are_computed_when_enabled() {
        let mut core = core_with("a\n\tb\n\tc\nd");
        core.set_folding_enabled(true);
        let regions = core.fold_regions();
        assert_eq!(regions, vec![FoldRegion { start: 0, end: 2 }]);
    }

    #[test]
    fn folding_hides_lines() {
        let mut core = core_with("a\n\tb\n\tc\nd");
        core.set_folding_enabled(true);
        assert!(core.toggle_fold_at(0));
        assert_eq!(core.visible_rows(), vec![0, 3]);
        assert!(core.is_hidden(1));
        assert!(core.is_hidden(2));
        assert!(!core.is_hidden(0));
        assert!(!core.is_hidden(3));
    }

    #[test]
    fn custom_ranges_override_builtin() {
        let mut core = core_with("{\n  a\n  b\n}\nz");
        core.set_fold_ranges(vec![FoldRegion { start: 0, end: 3 }]);
        assert_eq!(core.fold_regions(), vec![FoldRegion { start: 0, end: 3 }]);
        assert!(core.toggle_fold_at(0));
        assert_eq!(core.visible_rows(), vec![0, 4]);

        core.use_builtin_folds();
        // Built-in indentation also folds the brace block here.
        assert!(core.is_fold_start(0));
    }

    #[test]
    fn scroll_clamps_to_visible_lines() {
        let mut core = core_with("a\n\tb\n\tc\nd");
        core.set_geometry(80, 3); // 2 text rows
        core.set_folding_enabled(true);
        core.toggle_fold_at(0);
        core.set_scroll(99);
        assert_eq!(core.visible_count(), 2);
        assert_eq!(core.scroll, 0);
    }
}

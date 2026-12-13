//! Tiled windows: a Vim-style split tree of frames.
//!
//! Frames form a tree: a row frame lays its children out left-to-right
//! (vertical splits), a column frame lays them out top-to-bottom (horizontal
//! splits), and a leaf frame owns exactly one window. There are no floating
//! rectangles, titles, or z-order. Window positions and sizes are always
//! derived from the terminal text area.
//!
//! The root editor is the leaf with id `None`; editor windows use their window
//! id. With more than one pane, every leaf reserves one row at the bottom for a
//! status line, matching Vim's default laststatus=1 behaviour. Vertical splits
//! use one separator column between panes.

use ratatui::layout::Rect;

use crate::core::Core;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitDirection {
    /// Stack panes top-to-bottom (`:split`).
    Horizontal,
    /// Place panes side-by-side (`:vsplit`).
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowDirection {
    Left,
    Down,
    Up,
    Right,
}

#[derive(Clone, Debug)]
enum LayoutNode {
    Leaf(Option<u32>),
    Split {
        direction: SplitDirection,
        children: Vec<LayoutNode>,
        /// Relative sizes for each child. 100 is one base unit.
        weights: Vec<u32>,
    },
}

const BASE_WEIGHT: u32 = 100;

#[derive(Clone, Debug)]
pub struct Window {
    pub id: u32,
    pub title: String,
}

/// Geometry for one tiled pane. `rect` includes the pane's status line;
/// `content` is the drawable area above it.
#[derive(Clone, Copy, Debug)]
pub struct PaneLayout {
    pub id: Option<u32>,
    pub rect: Rect,
    pub content: Rect,
    pub status: Option<Rect>,
}

#[derive(Clone, Debug, Default)]
pub struct WindowLayout {
    pub panes: Vec<PaneLayout>,
    /// One-column separators between vertical splits.
    pub separators: Vec<Rect>,
}

pub struct WindowManager {
    /// Window metadata in creation order.
    pub windows: Vec<Window>,
    /// `None` means the root editor pane has focus.
    pub focused: Option<u32>,
    layout: LayoutNode,
    next_id: u32,
}

impl WindowManager {
    pub fn new() -> Self {
        WindowManager {
            windows: Vec::new(),
            focused: None,
            layout: LayoutNode::Leaf(None),
            next_id: 1,
        }
    }

    fn leaf_order(&self) -> Vec<Option<u32>> {
        let mut out = Vec::new();
        collect_leaves(&self.layout, &mut out);
        out
    }

    fn leaf_count(&self) -> usize {
        self.leaf_order().len()
    }

    fn insert_leaf(
        node: &mut LayoutNode,
        target: Option<u32>,
        new: Option<u32>,
        direction: SplitDirection,
        before: bool,
    ) -> bool {
        match node {
            LayoutNode::Leaf(id) if *id == target => {
                let old = node.clone();
                let new = LayoutNode::Leaf(new);
                let children = if before {
                    vec![new, old]
                } else {
                    vec![old, new]
                };
                *node = LayoutNode::Split {
                    direction,
                    children,
                    weights: vec![BASE_WEIGHT, BASE_WEIGHT],
                };
                true
            }
            LayoutNode::Leaf(_) => false,
            LayoutNode::Split {
                direction: own,
                children,
                weights,
            } => {
                if *own == direction {
                    if let Some(index) = children
                        .iter()
                        .position(|child| child.leaf() == Some(target))
                    {
                        let index = if before { index } else { index + 1 };
                        children.insert(index, LayoutNode::Leaf(new));
                        weights.insert(index, BASE_WEIGHT);
                        return true;
                    }
                }
                for child in children {
                    if Self::insert_leaf(child, target, new, direction, before) {
                        return true;
                    }
                }
                false
            }
        }
    }

    fn insert_window(&mut self, title: String, direction: SplitDirection, before: bool) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        let target = self.focused;
        if !Self::insert_leaf(&mut self.layout, target, Some(id), direction, before) {
            // Should not happen because every window is a leaf, but keep the
            // root usable if the tree was somehow out of sync.
            self.layout = LayoutNode::Split {
                direction,
                children: vec![LayoutNode::Leaf(None), LayoutNode::Leaf(Some(id))],
                weights: vec![BASE_WEIGHT, BASE_WEIGHT],
            };
        }
        self.windows.push(Window { id, title });
        self.focused = Some(id);
        id
    }

    fn remove_window(&mut self, id: u32) -> bool {
        let order = self.leaf_order();
        let Some(index) = order.iter().position(|pane| *pane == Some(id)) else {
            return false;
        };

        let old = std::mem::replace(&mut self.layout, LayoutNode::Leaf(None));
        let (layout, _) = remove_leaf(old, Some(id));
        self.layout = layout.unwrap_or(LayoutNode::Leaf(None));
        self.windows.retain(|window| window.id != id);

        if self.focused == Some(id) {
            let remaining = self.leaf_order();
            if remaining.is_empty() {
                self.layout = LayoutNode::Leaf(None);
                self.focused = None;
            } else {
                let index = index.saturating_sub(1).min(remaining.len() - 1);
                self.focused = remaining[index];
            }
        }
        true
    }

    fn has_leaf(&self, target: Option<u32>) -> bool {
        self.leaf_order().contains(&target)
    }

    fn only_window(&mut self, keep: Option<u32>) {
        self.windows.retain(|window| Some(window.id) == keep);
        self.layout = LayoutNode::Leaf(keep);
        self.focused = keep;
    }

    fn ensure_root(&mut self) {
        if self.has_leaf(None) {
            return;
        }
        if let Some(focused) = self.focused {
            Self::insert_leaf(
                &mut self.layout,
                Some(focused),
                None,
                SplitDirection::Horizontal,
                false,
            );
        } else {
            self.layout = LayoutNode::Leaf(None);
        }
    }

    fn layout(&self, area: Rect) -> WindowLayout {
        let mut out = WindowLayout::default();
        let multi = self.leaf_count() > 1;
        layout_node(&self.layout, area, multi, &mut out);
        out
    }

    fn pane_at(&self, area: Rect, x: u16, y: u16) -> Option<Option<u32>> {
        self.layout(area)
            .panes
            .into_iter()
            .find(|pane| contains(pane.rect, x, y))
            .map(|pane| pane.id)
    }

    fn focus_direction(&mut self, area: Rect, direction: WindowDirection) -> bool {
        let panes = self.layout(area).panes;
        let Some(current) = panes.iter().find(|pane| pane.id == self.focused) else {
            return false;
        };
        let current_center = center(current.rect);

        let mut best: Option<(Option<u32>, u32, bool)> = None;
        for pane in panes.iter().filter(|pane| pane.id != self.focused) {
            let other = center(pane.rect);
            let overlaps = match direction {
                WindowDirection::Left | WindowDirection::Right => {
                    pane.rect.y < current.rect.y + current.rect.height
                        && pane.rect.y + pane.rect.height > current.rect.y
                }
                WindowDirection::Up | WindowDirection::Down => {
                    pane.rect.x < current.rect.x + current.rect.width
                        && pane.rect.x + pane.rect.width > current.rect.x
                }
            };
            let eligible = match direction {
                WindowDirection::Left => other.0 < current_center.0,
                WindowDirection::Right => other.0 > current_center.0,
                WindowDirection::Up => other.1 < current_center.1,
                WindowDirection::Down => other.1 > current_center.1,
            };
            if !eligible {
                continue;
            }
            let distance = other.0.abs_diff(current_center.0) + other.1.abs_diff(current_center.1);
            let candidate = (pane.id, distance, overlaps);
            if best.is_none_or(|(_, best_distance, best_overlap)| {
                (overlaps && !best_overlap)
                    || (overlaps == best_overlap && distance < best_distance)
            }) {
                best = Some(candidate);
            }
        }

        if let Some((id, _, _)) = best {
            self.focused = id;
            true
        } else {
            false
        }
    }

    fn find_path(node: &LayoutNode, target: Option<u32>, path: &mut Vec<usize>) -> bool {
        match node {
            LayoutNode::Leaf(id) => *id == target,
            LayoutNode::Split { children, .. } => {
                for (index, child) in children.iter().enumerate() {
                    path.push(index);
                    if Self::find_path(child, target, path) {
                        return true;
                    }
                    path.pop();
                }
                false
            }
        }
    }

    fn path_to(&self, target: Option<u32>) -> Option<Vec<usize>> {
        let mut path = Vec::new();
        if Self::find_path(&self.layout, target, &mut path) {
            Some(path)
        } else {
            None
        }
    }

    fn split_rect_at_path(&self, area: Rect, path: &[usize]) -> Option<Rect> {
        let mut node = &self.layout;
        let mut rect = area;
        for &index in path {
            match node {
                LayoutNode::Split {
                    direction,
                    children,
                    weights,
                } => {
                    let rects = child_rects(*direction, rect, weights);
                    rect = *rects.get(index)?;
                    node = children.get(index)?;
                }
                LayoutNode::Leaf(_) => return None,
            }
        }
        Some(rect)
    }

    fn split_mut_at_path(&mut self, path: &[usize]) -> Option<&mut LayoutNode> {
        let mut node = &mut self.layout;
        for &index in path {
            node = match node {
                LayoutNode::Split { children, .. } => children.get_mut(index)?,
                LayoutNode::Leaf(_) => return None,
            };
        }
        Some(node)
    }

    fn adjust_weight(
        &mut self,
        area: Rect,
        split_path: &[usize],
        child_index: usize,
        delta_cells: i32,
    ) -> bool {
        let Some(rect) = self.split_rect_at_path(area, split_path) else {
            return false;
        };
        let Some(node) = self.split_mut_at_path(split_path) else {
            return false;
        };
        let LayoutNode::Split {
            direction,
            children,
            weights,
        } = node
        else {
            return false;
        };
        if child_index >= weights.len() {
            return false;
        }

        let separators = children.len().saturating_sub(1) as u16;
        let available = match direction {
            SplitDirection::Horizontal => rect.height,
            SplitDirection::Vertical => rect.width.saturating_sub(separators),
        }
        .max(1);
        let total_weight: u64 = weights.iter().map(|weight| u64::from(*weight)).sum();
        let step = ((delta_cells.unsigned_abs() as u64 * total_weight) / u64::from(available))
            .max(1) as u32;

        if delta_cells >= 0 {
            weights[child_index] = weights[child_index].saturating_add(step);
        } else {
            weights[child_index] = weights[child_index].saturating_sub(step).max(1);
        }
        true
    }

    fn resize_between(
        &mut self,
        area: Rect,
        left: Option<u32>,
        right: Option<u32>,
        delta_cells: i32,
    ) -> bool {
        let Some(left_path) = self.path_to(left) else {
            return false;
        };
        let Some(right_path) = self.path_to(right) else {
            return false;
        };
        let common = common_prefix_len(&left_path, &right_path);
        if common >= left_path.len() || common >= right_path.len() {
            return false;
        }
        let split_path = left_path[..common].to_vec();
        let left_index = left_path[common];
        let right_index = right_path[common];

        let Some(rect) = self.split_rect_at_path(area, &split_path) else {
            return false;
        };
        let Some(node) = self.split_mut_at_path(&split_path) else {
            return false;
        };
        let LayoutNode::Split {
            direction,
            children,
            weights,
        } = node
        else {
            return false;
        };
        if *direction != SplitDirection::Vertical
            || left_index >= weights.len()
            || right_index >= weights.len()
        {
            return false;
        }

        let separators = children.len().saturating_sub(1) as u16;
        let available = rect.width.saturating_sub(separators).max(1);
        let total_weight: u64 = weights.iter().map(|weight| u64::from(*weight)).sum();
        let step = ((delta_cells.unsigned_abs() as u64 * total_weight) / u64::from(available))
            .max(1) as u32;

        if delta_cells >= 0 {
            weights[left_index] = weights[left_index].saturating_add(step);
            weights[right_index] = weights[right_index].saturating_sub(step).max(1);
        } else {
            weights[left_index] = weights[left_index].saturating_sub(step).max(1);
            weights[right_index] = weights[right_index].saturating_add(step);
        }
        true
    }

    fn resize_focused(&mut self, area: Rect, axis: SplitDirection, delta_cells: i32) -> bool {
        let Some(path) = self.path_to(self.focused) else {
            return false;
        };
        let mut node = &self.layout;
        let mut split_path = Vec::new();
        let mut best: Option<(Vec<usize>, usize)> = None;
        for &index in &path {
            match node {
                LayoutNode::Split {
                    direction,
                    children,
                    ..
                } => {
                    if *direction == axis {
                        best = Some((split_path.clone(), index));
                    }
                    node = &children[index];
                    split_path.push(index);
                }
                LayoutNode::Leaf(_) => break,
            }
        }

        let Some((split_path, child_index)) = best else {
            return false;
        };
        self.adjust_weight(area, &split_path, child_index, delta_cells)
    }

    fn equalize(&mut self) {
        equalize_node(&mut self.layout);
    }
}

impl Default for WindowManager {
    fn default() -> Self {
        Self::new()
    }
}

impl LayoutNode {
    fn leaf(&self) -> Option<Option<u32>> {
        match self {
            LayoutNode::Leaf(id) => Some(*id),
            LayoutNode::Split { .. } => None,
        }
    }
}

fn collect_leaves(node: &LayoutNode, out: &mut Vec<Option<u32>>) {
    match node {
        LayoutNode::Leaf(id) => out.push(*id),
        LayoutNode::Split { children, .. } => {
            for child in children {
                collect_leaves(child, out);
            }
        }
    }
}

fn remove_leaf(node: LayoutNode, target: Option<u32>) -> (Option<LayoutNode>, bool) {
    match node {
        LayoutNode::Leaf(id) if id == target => (None, true),
        LayoutNode::Leaf(id) => (Some(LayoutNode::Leaf(id)), false),
        LayoutNode::Split {
            direction,
            children,
            weights,
        } => {
            let mut found = false;
            let mut new_children = Vec::new();
            let mut new_weights = Vec::new();
            for (index, child) in children.into_iter().enumerate() {
                let weight = weights.get(index).copied().unwrap_or(BASE_WEIGHT);
                let (child, removed) = remove_leaf(child, target);
                found |= removed;
                if let Some(child) = child {
                    new_children.push(child);
                    new_weights.push(weight);
                }
            }
            if !found {
                return (
                    Some(LayoutNode::Split {
                        direction,
                        children: new_children,
                        weights: new_weights,
                    }),
                    false,
                );
            }
            match new_children.len() {
                0 => (None, true),
                1 => (new_children.pop(), true),
                _ => (
                    Some(LayoutNode::Split {
                        direction,
                        children: new_children,
                        weights: new_weights,
                    }),
                    true,
                ),
            }
        }
    }
}

fn layout_node(node: &LayoutNode, rect: Rect, multi: bool, out: &mut WindowLayout) {
    match node {
        LayoutNode::Leaf(id) => {
            let status_height = u16::from(multi && rect.height > 0);
            let content = Rect::new(
                rect.x,
                rect.y,
                rect.width,
                rect.height.saturating_sub(status_height),
            );
            let status = (status_height > 0)
                .then(|| Rect::new(rect.x, rect.y + content.height, rect.width, status_height));
            out.panes.push(PaneLayout {
                id: *id,
                rect,
                content,
                status,
            });
        }
        LayoutNode::Split {
            direction,
            children,
            weights,
        } => {
            let rects = child_rects(*direction, rect, weights);
            for (index, (child, child_rect)) in children.iter().zip(rects.iter()).enumerate() {
                layout_node(child, *child_rect, multi, out);
                if *direction == SplitDirection::Vertical && index + 1 < children.len() {
                    out.separators.push(Rect::new(
                        child_rect.x + child_rect.width,
                        rect.y,
                        1,
                        rect.height,
                    ));
                }
            }
        }
    }
}

fn child_rects(direction: SplitDirection, rect: Rect, weights: &[u32]) -> Vec<Rect> {
    match direction {
        SplitDirection::Horizontal => {
            let heights = distribute_weighted(rect.height, weights);
            let mut y = rect.y;
            heights
                .into_iter()
                .map(|height| {
                    let child = Rect::new(rect.x, y, rect.width, height);
                    y = y.saturating_add(height);
                    child
                })
                .collect()
        }
        SplitDirection::Vertical => {
            let separators = weights.len().saturating_sub(1) as u16;
            let widths = distribute_weighted(rect.width.saturating_sub(separators), weights);
            let mut x = rect.x;
            widths
                .into_iter()
                .map(|width| {
                    let child = Rect::new(x, rect.y, width, rect.height);
                    x = x.saturating_add(width).saturating_add(1);
                    child
                })
                .collect()
        }
    }
}

fn distribute_weighted(total: u16, weights: &[u32]) -> Vec<u16> {
    let count = weights.len();
    if count == 0 {
        return Vec::new();
    }
    if total <= count as u16 {
        return (0..count)
            .map(|index| u16::from((index as u16) < total))
            .collect();
    }

    let base_total = u32::from(total - count as u16);
    let weight_sum: u32 = weights.iter().copied().sum::<u32>().max(1);
    let mut sizes: Vec<u16> = weights
        .iter()
        .map(|weight| {
            let share = base_total * weight / weight_sum;
            1 + share.min(u32::from(u16::MAX - 1)) as u16
        })
        .collect();
    let used: u32 = sizes.iter().map(|size| u32::from(*size)).sum();
    let remainder = u32::from(total).saturating_sub(used);
    if let Some(last) = sizes.last_mut() {
        *last = last.saturating_add(remainder as u16);
    }
    sizes
}

fn common_prefix_len(left: &[usize], right: &[usize]) -> usize {
    left.iter()
        .zip(right.iter())
        .take_while(|(a, b)| a == b)
        .count()
}

fn equalize_node(node: &mut LayoutNode) {
    if let LayoutNode::Split {
        children, weights, ..
    } = node
    {
        for child in children.iter_mut() {
            equalize_node(child);
        }
        *weights = vec![BASE_WEIGHT; children.len()];
    }
}

fn contains(rect: Rect, x: u16, y: u16) -> bool {
    x >= rect.x
        && x < rect.x.saturating_add(rect.width)
        && y >= rect.y
        && y < rect.y.saturating_add(rect.height)
}

fn center(rect: Rect) -> (u32, u32) {
    (
        u32::from(rect.x) + u32::from(rect.width) / 2,
        u32::from(rect.y) + u32::from(rect.height) / 2,
    )
}

impl Core {
    /// The area available to tiled panes (above the command/status line).
    pub fn text_area(&self) -> Rect {
        Rect::new(
            0,
            0,
            self.width.max(1),
            self.height.saturating_sub(1).max(1),
        )
    }

    pub fn panes(&self) -> WindowLayout {
        self.windows.layout(self.text_area())
    }

    pub fn pane_layout(&self, pane: Option<u32>) -> Option<PaneLayout> {
        self.panes()
            .panes
            .into_iter()
            .find(|layout| layout.id == pane)
    }

    pub fn pane_content_rect(&self, pane: Option<u32>) -> Option<Rect> {
        self.pane_layout(pane).map(|layout| layout.content)
    }

    pub fn root_content_rect(&self) -> Rect {
        self.pane_content_rect(None).unwrap_or_else(|| {
            Rect::new(
                0,
                0,
                self.width.max(1),
                self.height.saturating_sub(1).max(1),
            )
        })
    }

    /// Create a tiled window adjacent to the focused pane and focus it.
    pub fn create_window(&mut self, title: String, direction: SplitDirection, before: bool) -> u32 {
        let id = self.windows.insert_window(title, direction, before);
        self.update_view_size();
        id
    }

    pub fn close_window(&mut self, id: u32) -> bool {
        let removed = self.windows.remove_window(id);
        if removed {
            self.window_documents.remove(&id);
            self.pending_editor_windows.retain(|window| *window != id);
            self.pending_window_closes.retain(|window| *window != id);
            self.update_view_size();
        }
        removed
    }

    pub fn focus_window(&mut self, id: u32) -> bool {
        if !self.windows.windows.iter().any(|window| window.id == id) {
            return false;
        }
        self.windows.focused = Some(id);
        self.update_view_size();
        true
    }

    pub fn focus_editor(&mut self) {
        self.windows.ensure_root();
        self.windows.focused = None;
        self.update_view_size();
    }

    /// Keep only one pane (root when `keep` is `None`).
    pub fn only_window(&mut self, keep: Option<u32>) -> bool {
        if let Some(id) = keep {
            if !self.windows.windows.iter().any(|window| window.id == id) {
                return false;
            }
        }
        let ids: Vec<u32> = self
            .windows
            .windows
            .iter()
            .map(|window| window.id)
            .filter(|id| Some(*id) != keep)
            .collect();
        for id in ids {
            self.window_documents.remove(&id);
            self.pending_editor_windows.retain(|window| *window != id);
            self.pending_window_closes.retain(|window| *window != id);
        }
        self.windows.only_window(keep);
        self.update_view_size();
        true
    }

    pub fn focus_pane(&mut self, pane: Option<u32>) -> bool {
        match pane {
            Some(id) => self.focus_window(id),
            None => {
                self.focus_editor();
                true
            }
        }
    }

    pub fn focus_direction(&mut self, direction: WindowDirection) -> bool {
        let changed = self.windows.focus_direction(self.text_area(), direction);
        if changed {
            self.update_view_size();
        }
        changed
    }

    /// Resize the boundary between two adjacent panes by `delta_cells`.
    pub fn resize_between(
        &mut self,
        left: Option<u32>,
        right: Option<u32>,
        delta_cells: i32,
    ) -> bool {
        let changed = self
            .windows
            .resize_between(self.text_area(), left, right, delta_cells);
        if changed {
            self.update_view_size();
        }
        changed
    }

    /// Resize the focused pane along `axis` (`Horizontal` = height,
    /// `Vertical` = width).
    pub fn resize_focused(&mut self, axis: SplitDirection, delta_cells: i32) -> bool {
        let changed = self
            .windows
            .resize_focused(self.text_area(), axis, delta_cells);
        if changed {
            self.update_view_size();
        }
        changed
    }

    pub fn equalize_windows(&mut self) {
        self.windows.equalize();
        self.update_view_size();
    }

    pub fn focused_window_id(&self) -> Option<u32> {
        self.windows.focused
    }

    #[allow(dead_code)]
    pub fn focused_window(&self) -> Option<&Window> {
        self.windows
            .focused
            .and_then(|id| self.windows.windows.iter().find(|window| window.id == id))
    }

    pub fn window(&self, id: u32) -> Option<&Window> {
        self.windows.windows.iter().find(|window| window.id == id)
    }

    pub fn windows(&self) -> &[Window] {
        &self.windows.windows
    }

    pub fn window_count(&self) -> usize {
        self.windows.windows.len()
    }

    /// The tiled pane containing `(x, y)`. `Some(None)` is the root editor.
    pub fn window_at(&self, x: u16, y: u16) -> Option<Option<u32>> {
        self.windows.pane_at(self.text_area(), x, y)
    }

    pub fn cycle_windows(&mut self, backwards: bool) {
        let panes = self.windows.leaf_order();
        if panes.is_empty() {
            return;
        }
        let current = panes
            .iter()
            .position(|pane| *pane == self.windows.focused)
            .unwrap_or(0);
        let next = if backwards {
            (current + panes.len() - 1) % panes.len()
        } else {
            (current + 1) % panes.len()
        };
        self.windows.focused = panes[next];
        self.update_view_size();
    }

    pub fn set_window_title(&mut self, id: u32, title: String) -> bool {
        if let Some(window) = self
            .windows
            .windows
            .iter_mut()
            .find(|window| window.id == id)
        {
            window.title = title;
            true
        } else {
            false
        }
    }

    /// Kept as a no-op for callers from the old floating-window API.
    pub fn clamp_windows(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::Buffer;

    fn core() -> Core {
        let mut core = Core::new(Buffer::empty());
        core.set_geometry(80, 24);
        core
    }

    fn rects(core: &Core) -> Vec<(Option<u32>, Rect)> {
        core.panes()
            .panes
            .into_iter()
            .map(|pane| (pane.id, pane.rect))
            .collect()
    }

    #[test]
    fn first_window_splits_root_into_two_rows() {
        let mut core = core();
        let id = core.create_window("Test".to_string(), SplitDirection::Horizontal, true);
        let panes = core.panes().panes;
        assert_eq!(panes.len(), 2);
        assert_eq!(panes[0].id, Some(id));
        assert_eq!(panes[1].id, None);
        assert_eq!(panes[0].rect.y, 0);
        assert_eq!(panes[1].rect.y, panes[0].rect.y + panes[0].rect.height);
        assert_eq!(core.focused_window_id(), Some(id));
        assert!(panes[0].status.is_some());
    }

    #[test]
    fn vertical_split_has_separator_column() {
        let mut core = core();
        let id = core.create_window("A".to_string(), SplitDirection::Vertical, false);
        let layout = core.panes();
        assert_eq!(layout.panes.len(), 2);
        assert_eq!(layout.separators.len(), 1);
        assert_eq!(layout.separators[0].width, 1);
        assert_eq!(layout.panes[0].id, None);
        assert_eq!(layout.panes[1].id, Some(id));
    }

    #[test]
    fn repeated_splits_share_a_parent_frame() {
        let mut core = core();
        let a = core.create_window("A".to_string(), SplitDirection::Horizontal, true);
        core.focus_editor();
        let b = core.create_window("B".to_string(), SplitDirection::Horizontal, true);
        let ids: Vec<_> = core.panes().panes.into_iter().map(|pane| pane.id).collect();
        assert_eq!(ids, vec![Some(a), Some(b), None]);
    }

    #[test]
    fn close_flattens_frame_and_focuses_neighbor() {
        let mut core = core();
        let a = core.create_window("A".to_string(), SplitDirection::Horizontal, true);
        let b = core.create_window("B".to_string(), SplitDirection::Horizontal, false);
        assert!(core.close_window(b));
        assert_eq!(core.window_count(), 1);
        assert_eq!(core.focused_window_id(), Some(a));
        assert_eq!(core.panes().panes.len(), 2);
        assert!(core.close_window(a));
        assert_eq!(core.panes().panes.len(), 1);
        assert_eq!(core.focused_window_id(), None);
    }

    #[test]
    fn direction_focus_moves_between_tiles() {
        let mut core = core();
        let right = core.create_window("Right".to_string(), SplitDirection::Vertical, false);
        let right_rect = core.pane_content_rect(Some(right)).unwrap();
        let root_rect = core.pane_content_rect(None).unwrap();
        assert!(right_rect.x > root_rect.x);
        assert!(core.focus_direction(WindowDirection::Left));
        assert_eq!(core.focused_window_id(), None);
        assert!(core.focus_direction(WindowDirection::Right));
        assert_eq!(core.focused_window_id(), Some(right));
    }

    #[test]
    fn pane_hit_testing_includes_root() {
        let mut core = core();
        let left = core.create_window("Left".to_string(), SplitDirection::Vertical, true);
        let rects = rects(&core);
        let left_rect = rects.iter().find(|(id, _)| *id == Some(left)).unwrap().1;
        let root_rect = rects.iter().find(|(id, _)| id.is_none()).unwrap().1;
        assert_eq!(core.window_at(left_rect.x, left_rect.y), Some(Some(left)));
        assert_eq!(core.window_at(root_rect.x, root_rect.y), Some(None));
    }

    #[test]
    fn content_rect_excludes_status_line_when_tiled() {
        let mut core = core();
        core.create_window("T".to_string(), SplitDirection::Horizontal, true);
        let layout = core.panes();
        let pane = layout.panes[0];
        assert_eq!(pane.content.height + 1, pane.rect.height);
        assert_eq!(pane.status.unwrap().height, 1);
    }

    #[test]
    fn only_window_keeps_one_pane_and_focus_editor_restores_root() {
        let mut core = core();
        let a = core.create_window("A".to_string(), SplitDirection::Horizontal, true);
        let b = core.create_window("B".to_string(), SplitDirection::Horizontal, false);
        assert_eq!(core.panes().panes.len(), 3);

        assert!(core.only_window(Some(a)));
        assert_eq!(core.window_count(), 1);
        assert_eq!(core.panes().panes.len(), 1);
        assert_eq!(core.focused_window_id(), Some(a));
        assert!(!core.window_has_document(b));

        core.focus_editor();
        assert_eq!(core.focused_window_id(), None);
        assert_eq!(core.panes().panes.len(), 2);
    }

    #[test]
    fn resizing_vertical_split_changes_pane_widths() {
        let mut core = core();
        let left = core.create_window("L".to_string(), SplitDirection::Vertical, true);
        let before = core.pane_content_rect(Some(left)).unwrap().width;
        assert!(core.resize_between(Some(left), None, 5));
        let after = core.pane_content_rect(Some(left)).unwrap().width;
        assert!(after > before, "before={before} after={after}");
        core.equalize_windows();
        assert_eq!(core.pane_content_rect(Some(left)).unwrap().width, before);
    }

    #[test]
    fn resizing_focused_pane_changes_height() {
        let mut core = core();
        let id = core.create_window("T".to_string(), SplitDirection::Horizontal, true);
        let before = core.pane_content_rect(Some(id)).unwrap().height;
        assert!(core.resize_focused(SplitDirection::Horizontal, 5));
        let after = core.pane_content_rect(Some(id)).unwrap().height;
        assert!(after > before, "before={before} after={after}");
    }
}

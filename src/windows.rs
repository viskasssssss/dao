//! Plugin-managed windows: metadata, focus, z-order, and geometry.
//!
//! The core owns the geometry, borders, focus and z-order so window management
//! is consistent for every plugin. Plugins own the *content*: they receive a
//! canvas for each window's content area and callbacks for input.
//!
//! Coordinates for window rectangles are absolute terminal cells. Windows are
//! kept inside the text area (above the status line). Plugin render/mouse
//! coordinates are relative to each window's content area (the rect inset by
//! the border, when present).

use ratatui::layout::Rect;

use crate::core::Core;

#[derive(Clone, Debug)]
pub struct Window {
    pub id: u32,
    pub title: String,
    pub rect: Rect,
    pub border: bool,
}

pub struct WindowManager {
    /// Bottom-to-top z-order.
    pub windows: Vec<Window>,
    /// `None` means the editor background has focus.
    pub focused: Option<u32>,
    next_id: u32,
}

impl WindowManager {
    pub fn new() -> Self {
        WindowManager {
            windows: Vec::new(),
            focused: None,
            next_id: 1,
        }
    }
}

impl Default for WindowManager {
    fn default() -> Self {
        Self::new()
    }
}

impl Core {
    /// The area available to windows (above the status line).
    pub fn text_area(&self) -> Rect {
        Rect::new(
            0,
            0,
            self.width.max(1),
            self.height.saturating_sub(1).max(1),
        )
    }

    fn min_window_size(border: bool) -> (u16, u16) {
        if border {
            (8, 3)
        } else {
            (1, 1)
        }
    }

    fn clamp_window_rect(&self, rect: Rect, border: bool) -> Rect {
        let area = self.text_area();
        let (min_w, min_h) = Self::min_window_size(border);
        let width = rect.width.clamp(min_w, area.width.max(min_w));
        let height = rect.height.clamp(min_h, area.height.max(min_h));
        let x = rect.x.min(area.width.saturating_sub(width));
        let y = rect.y.min(area.height.saturating_sub(height));
        Rect::new(x, y, width, height)
    }

    /// Create a window and focus it. `rect` is clamped to the text area.
    pub fn create_window(&mut self, title: String, rect: Option<Rect>, border: bool) -> u32 {
        let area = self.text_area();
        let (min_w, min_h) = Self::min_window_size(border);
        let rect = rect.unwrap_or_else(|| {
            let width = 44.min(area.width).max(min_w);
            let height = 12.min(area.height).max(min_h);
            Rect::new(
                area.width.saturating_sub(width) / 2,
                area.height.saturating_sub(height) / 2,
                width,
                height,
            )
        });
        let rect = self.clamp_window_rect(rect, border);

        let id = self.windows.next_id;
        self.windows.next_id += 1;
        self.windows.windows.push(Window {
            id,
            title,
            rect,
            border,
        });
        self.windows.focused = Some(id);
        id
    }

    pub fn close_window(&mut self, id: u32) -> bool {
        let before = self.windows.windows.len();
        self.windows.windows.retain(|w| w.id != id);
        let removed = self.windows.windows.len() != before;
        if removed && self.windows.focused == Some(id) {
            self.windows.focused = self.windows.windows.last().map(|w| w.id);
        }
        removed
    }

    pub fn focus_window(&mut self, id: u32) -> bool {
        if !self.windows.windows.iter().any(|w| w.id == id) {
            return false;
        }
        self.windows.focused = Some(id);
        self.bring_to_front(id);
        true
    }

    pub fn focus_editor(&mut self) {
        self.windows.focused = None;
    }

    pub fn focused_window_id(&self) -> Option<u32> {
        self.windows.focused
    }

    pub fn focused_window(&self) -> Option<&Window> {
        self.windows
            .focused
            .and_then(|id| self.windows.windows.iter().find(|w| w.id == id))
    }

    pub fn window(&self, id: u32) -> Option<&Window> {
        self.windows.windows.iter().find(|w| w.id == id)
    }

    pub fn windows(&self) -> &[Window] {
        &self.windows.windows
    }

    pub fn window_count(&self) -> usize {
        self.windows.windows.len()
    }

    /// The topmost window containing `(x, y)`, if any.
    pub fn window_at(&self, x: u16, y: u16) -> Option<u32> {
        self.windows
            .windows
            .iter()
            .rev()
            .find(|w| {
                x >= w.rect.x
                    && x < w.rect.x + w.rect.width
                    && y >= w.rect.y
                    && y < w.rect.y + w.rect.height
            })
            .map(|w| w.id)
    }

    pub fn bring_to_front(&mut self, id: u32) {
        if let Some(pos) = self.windows.windows.iter().position(|w| w.id == id) {
            let window = self.windows.windows.remove(pos);
            self.windows.windows.push(window);
        }
    }

    /// Cycle focus through the editor and all windows (in creation order).
    pub fn cycle_windows(&mut self, backwards: bool) {
        let mut ids: Vec<u32> = self.windows.windows.iter().map(|w| w.id).collect();
        ids.sort_unstable();
        let count = ids.len() + 1; // editor + windows
        let current = match self.windows.focused {
            Some(id) => ids
                .iter()
                .position(|&candidate| candidate == id)
                .map(|index| index + 1)
                .unwrap_or(0),
            None => 0,
        };
        let next = if backwards {
            (current + count - 1) % count
        } else {
            (current + 1) % count
        };
        if next == 0 {
            self.focus_editor();
        } else {
            self.focus_window(ids[next - 1]);
        }
    }

    pub fn set_window_title(&mut self, id: u32, title: String) -> bool {
        if let Some(window) = self.windows.windows.iter_mut().find(|w| w.id == id) {
            window.title = title;
            true
        } else {
            false
        }
    }

    pub fn set_window_rect(&mut self, id: u32, rect: Rect) -> bool {
        if let Some(pos) = self.windows.windows.iter().position(|w| w.id == id) {
            let border = self.windows.windows[pos].border;
            let rect = self.clamp_window_rect(rect, border);
            self.windows.windows[pos].rect = rect;
            true
        } else {
            false
        }
    }

    pub fn move_window(&mut self, id: u32, x: i64, y: i64) -> bool {
        let Some(window) = self.window(id).cloned() else {
            return false;
        };
        let rect = Rect::new(
            x.max(0) as u16,
            y.max(0) as u16,
            window.rect.width,
            window.rect.height,
        );
        self.set_window_rect(id, rect)
    }

    pub fn resize_window(&mut self, id: u32, width: i64, height: i64) -> bool {
        let Some(window) = self.window(id).cloned() else {
            return false;
        };
        let rect = Rect::new(
            window.rect.x,
            window.rect.y,
            width.max(1) as u16,
            height.max(1) as u16,
        );
        self.set_window_rect(id, rect)
    }

    /// Keep all windows inside the text area after a terminal resize.
    pub fn clamp_windows(&mut self) {
        let windows = std::mem::take(&mut self.windows.windows);
        self.windows.windows = windows
            .into_iter()
            .map(|mut window| {
                window.rect = self.clamp_window_rect(window.rect, window.border);
                window
            })
            .collect();
        if let Some(id) = self.windows.focused {
            if !self.windows.windows.iter().any(|w| w.id == id) {
                self.windows.focused = None;
            }
        }
    }

    /// The drawable area inside a window's border.
    pub fn content_rect(&self, window: &Window) -> Rect {
        if window.border {
            Rect::new(
                window.rect.x + 1,
                window.rect.y + 1,
                window.rect.width.saturating_sub(2),
                window.rect.height.saturating_sub(2),
            )
        } else {
            window.rect
        }
    }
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

    #[test]
    fn creates_centered_window_and_focuses_it() {
        let mut core = core();
        let id = core.create_window("Test".to_string(), None, true);
        let window = core.window(id).unwrap();
        assert_eq!(window.rect.width, 44);
        assert_eq!(window.rect.height, 12);
        assert_eq!(core.focused_window_id(), Some(id));
        assert_eq!(core.window_count(), 1);
    }

    #[test]
    fn z_order_and_hit_testing() {
        let mut core = core();
        let a = core.create_window("A".to_string(), Some(Rect::new(2, 2, 20, 8)), true);
        let b = core.create_window("B".to_string(), Some(Rect::new(5, 4, 20, 8)), true);
        // B is on top and focused.
        assert_eq!(core.window_at(6, 5), Some(b));
        assert_eq!(core.focused_window_id(), Some(b));

        // Focusing A brings it to the front.
        core.focus_window(a);
        assert_eq!(core.window_at(6, 5), Some(a));
        assert_eq!(core.windows().last().unwrap().id, a);
    }

    #[test]
    fn move_and_resize_are_clamped() {
        let mut core = core();
        let id = core.create_window("T".to_string(), Some(Rect::new(0, 0, 20, 10)), true);
        core.move_window(id, 999, 999);
        let window = core.window(id).unwrap();
        assert_eq!(window.rect.x + window.rect.width, 80);
        assert_eq!(window.rect.y + window.rect.height, 23);

        core.resize_window(id, 999, 999);
        let window = core.window(id).unwrap();
        assert_eq!(window.rect.width, 80);
        assert_eq!(window.rect.height, 23);
    }

    #[test]
    fn resize_keeps_minimum_size() {
        let mut core = core();
        let id = core.create_window("T".to_string(), Some(Rect::new(2, 2, 20, 10)), true);
        core.resize_window(id, 1, 1);
        let window = core.window(id).unwrap();
        assert_eq!(window.rect.width, 8);
        assert_eq!(window.rect.height, 3);
    }

    #[test]
    fn cycle_includes_editor_and_windows() {
        let mut core = core();
        let a = core.create_window("A".to_string(), None, true);
        let b = core.create_window("B".to_string(), None, true);
        // Current is B (created last). Next -> editor.
        core.cycle_windows(false);
        assert_eq!(core.focused_window_id(), None);
        core.cycle_windows(false);
        assert_eq!(core.focused_window_id(), Some(a));
        core.cycle_windows(false);
        assert_eq!(core.focused_window_id(), Some(b));
        core.cycle_windows(true);
        assert_eq!(core.focused_window_id(), Some(a));
    }

    #[test]
    fn close_refocuses_top_window() {
        let mut core = core();
        let a = core.create_window("A".to_string(), None, true);
        let b = core.create_window("B".to_string(), None, true);
        assert!(core.close_window(b));
        assert_eq!(core.focused_window_id(), Some(a));
        assert!(core.close_window(a));
        assert_eq!(core.focused_window_id(), None);
        assert_eq!(core.window_count(), 0);
    }

    #[test]
    fn content_rect_insets_bordered_windows() {
        let mut core = core();
        let id = core.create_window("T".to_string(), Some(Rect::new(3, 4, 20, 10)), true);
        let window = core.window(id).unwrap();
        assert_eq!(core.content_rect(window), Rect::new(4, 5, 18, 8));
    }
}

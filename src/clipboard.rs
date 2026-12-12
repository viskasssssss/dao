//! System clipboard access with a graceful in-process fallback.
//!
//! Dao talks to the OS clipboard through `arboard`. In environments where no
//! clipboard is available (headless sessions, CI, tests), it transparently falls
//! back to an in-process buffer so copy/paste still work within the editor.
//!
//! Set `DAO_NO_CLIPBOARD=1` to force the fallback.

pub struct Clipboard {
    system: Option<arboard::Clipboard>,
    tried: bool,
    fallback: Option<String>,
}

impl Clipboard {
    pub fn new() -> Self {
        Clipboard {
            system: None,
            tried: false,
            fallback: None,
        }
    }

    /// Lazily open the system clipboard on first use.
    fn system(&mut self) -> Option<&mut arboard::Clipboard> {
        if !self.tried {
            self.tried = true;
            self.system = try_open_system();
        }
        self.system.as_mut()
    }

    /// Put `text` on the clipboard. Returns `true` if the system clipboard was
    /// updated, `false` if only the in-process fallback holds it.
    pub fn set(&mut self, text: &str) -> bool {
        self.fallback = Some(text.to_string());
        if let Some(cb) = self.system() {
            if cb.set_text(text.to_string()).is_ok() {
                return true;
            }
        }
        false
    }

    /// Read the clipboard, preferring the system clipboard.
    pub fn get(&mut self) -> Option<String> {
        if let Some(cb) = self.system() {
            if let Ok(text) = cb.get_text() {
                if !text.is_empty() {
                    return Some(text);
                }
            }
        }
        self.fallback.clone()
    }
}

impl Default for Clipboard {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
fn try_open_system() -> Option<arboard::Clipboard> {
    None
}

#[cfg(not(test))]
fn try_open_system() -> Option<arboard::Clipboard> {
    if std::env::var_os("DAO_NO_CLIPBOARD").is_some() {
        return None;
    }
    arboard::Clipboard::new().ok()
}

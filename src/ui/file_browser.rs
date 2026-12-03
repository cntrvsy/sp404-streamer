//! Built-in yazi-style TUI file browser for Sample Crate audio, OLED images, and folders.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState, Paragraph};

use crate::ui::theme::{Theme, sanitize_display, truncate_display};
use crate::ui::worker::is_supported_audio_extension;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserFilter {
    Audio,
    Images,
    DirectoriesOnly,
}

#[derive(Debug, Clone)]
pub struct BrowserEntry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub size_bytes: u64,
}

pub struct FileBrowserState {
    pub current_dir: PathBuf,
    pub entries: Vec<BrowserEntry>,
    pub cursor_memory: HashMap<PathBuf, PathBuf>,
    pub selected_path: Option<PathBuf>,
    pub show_hidden: bool,
    pub filter: BrowserFilter,
}

impl FileBrowserState {
    pub fn default_start_dir() -> PathBuf {
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            for sub in ["Samples", "Music", "Downloads"] {
                let candidate = home.join(sub);
                if candidate.is_dir() {
                    return candidate;
                }
            }
            if home.is_dir() {
                return home;
            }
        }
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))
    }

    pub fn new(start_dir: PathBuf, filter: BrowserFilter) -> Self {
        let dir = if start_dir.is_dir() {
            start_dir
        } else {
            PathBuf::from("/")
        };
        let mut state = Self {
            current_dir: dir,
            entries: Vec::new(),
            cursor_memory: HashMap::new(),
            selected_path: None,
            show_hidden: false,
            filter,
        };
        state.refresh();
        state
    }

    pub fn refresh(&mut self) {
        let prev_sel = self.selected_path.clone();
        self.entries.clear();

        if let Ok(read_dir) = fs::read_dir(&self.current_dir) {
            for entry in read_dir.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if !self.show_hidden && name.starts_with('.') {
                    continue;
                }
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                let is_dir = meta.is_dir();
                if !is_dir {
                    match self.filter {
                        BrowserFilter::DirectoriesOnly => continue,
                        BrowserFilter::Audio => {
                            if !is_supported_audio_extension(&path) {
                                continue;
                            }
                        }
                        BrowserFilter::Images => {
                            if !is_supported_image(&path) {
                                continue;
                            }
                        }
                    }
                }
                self.entries.push(BrowserEntry {
                    path,
                    name,
                    is_dir,
                    size_bytes: if is_dir { 0 } else { meta.len() },
                });
            }
        }

        self.entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });

        // Restore previous selection -> remembered dir cursor -> first entry
        if let Some(prev) = prev_sel
            && self.entries.iter().any(|e| e.path == prev)
        {
            self.selected_path = Some(prev);
        } else if let Some(mem) = self.cursor_memory.get(&self.current_dir)
            && self.entries.iter().any(|e| &e.path == mem)
        {
            self.selected_path = Some(mem.clone());
        } else {
            self.selected_path = self.entries.first().map(|e| e.path.clone());
        }
    }

    pub fn selected_index(&self) -> Option<usize> {
        let path = self.selected_path.as_ref()?;
        self.entries.iter().position(|e| &e.path == path)
    }

    pub fn selected_entry(&self) -> Option<&BrowserEntry> {
        self.selected_index().and_then(|i| self.entries.get(i))
    }

    pub fn move_down(&mut self) {
        if self.entries.is_empty() {
            self.selected_path = None;
            return;
        }
        let next = match self.selected_index() {
            Some(i) if i + 1 < self.entries.len() => i + 1,
            Some(i) => i,
            None => 0,
        };
        let path = self.entries[next].path.clone();
        self.selected_path = Some(path.clone());
        self.cursor_memory.insert(self.current_dir.clone(), path);
    }

    pub fn move_up(&mut self) {
        if self.entries.is_empty() {
            self.selected_path = None;
            return;
        }
        let prev = match self.selected_index() {
            Some(i) => i.saturating_sub(1),
            None => 0,
        };
        let path = self.entries[prev].path.clone();
        self.selected_path = Some(path.clone());
        self.cursor_memory.insert(self.current_dir.clone(), path);
    }

    pub fn select_by_index(&mut self, idx: usize) {
        if let Some(entry) = self.entries.get(idx) {
            let path = entry.path.clone();
            self.selected_path = Some(path.clone());
            self.cursor_memory.insert(self.current_dir.clone(), path);
        }
    }

    /// Enters selected directory (updating cursor memory) or returns selected file path.
    pub fn enter_selected(&mut self) -> Option<PathBuf> {
        let entry = self.selected_entry()?.clone();
        if entry.is_dir {
            self.cursor_memory
                .insert(self.current_dir.clone(), entry.path.clone());
            self.current_dir = entry.path;
            self.selected_path = None;
            self.refresh();
            None
        } else {
            Some(entry.path)
        }
    }

    /// Moves to parent directory and restores cursor onto the directory we exited.
    pub fn go_parent(&mut self) {
        let Some(parent) = self.current_dir.parent().map(Path::to_path_buf) else {
            return;
        };
        if let Some(sel) = &self.selected_path {
            self.cursor_memory
                .insert(self.current_dir.clone(), sel.clone());
        }
        let exited_child = self.current_dir.clone();
        self.current_dir = parent;
        self.selected_path = Some(exited_child.clone());
        self.cursor_memory
            .insert(self.current_dir.clone(), exited_child);
        self.refresh();
    }

    pub fn toggle_hidden(&mut self) {
        self.show_hidden = !self.show_hidden;
        self.refresh();
    }
}

pub fn render_file_browser(
    frame: &mut Frame,
    area: Rect,
    state: &FileBrowserState,
    list_state: &mut ListState,
    focused: bool,
    title: &str,
    theme: &Theme,
) -> Option<Rect> {
    if area.width < 8 || area.height < 4 {
        return None;
    }

    let block = theme.pane_block(title, focused);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let rows = Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).split(inner);

    // Path header bar
    let dir_str = shorten_home(&state.current_dir);
    let max_dir_w = rows[0].width.saturating_sub(2).max(6) as usize;
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            truncate_display(&dir_str, max_dir_w),
            Style::default().fg(theme.info).add_modifier(Modifier::BOLD),
        ))),
        rows[0],
    );

    if state.entries.is_empty() {
        frame.render_widget(
            Paragraph::new(Span::styled(
                "  (empty)",
                Style::default().fg(theme.fg_muted),
            ))
            .alignment(Alignment::Left),
            rows[1],
        );
        return None;
    }

    list_state.select(state.selected_index());
    let show_size = rows[1].width >= 30;
    let max_name_w = if show_size {
        rows[1].width.saturating_sub(11).max(8) as usize
    } else {
        rows[1].width.saturating_sub(4).max(6) as usize
    };

    let items: Vec<ListItem<'_>> = state
        .entries
        .iter()
        .map(|entry| {
            let clean = truncate_display(&entry.name, max_name_w);
            if entry.is_dir {
                ListItem::new(Line::from(vec![
                    Span::styled(
                        "▸ ",
                        Style::default().fg(theme.info).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("{clean}/"),
                        Style::default().fg(theme.info).add_modifier(Modifier::BOLD),
                    ),
                ]))
            } else if show_size {
                let sz = format_size(entry.size_bytes);
                let name_len = clean.chars().count();
                let pad = max_name_w.saturating_sub(name_len) + 1;
                ListItem::new(Line::from(vec![
                    Span::styled("· ", Style::default().fg(theme.fg_muted)),
                    Span::styled(clean, Style::default().fg(theme.fg)),
                    Span::raw(" ".repeat(pad)),
                    Span::styled(format!("{sz:>6}"), Style::default().fg(theme.fg_muted)),
                ]))
            } else {
                ListItem::new(Line::from(vec![
                    Span::styled("· ", Style::default().fg(theme.fg_muted)),
                    Span::styled(clean, Style::default().fg(theme.fg)),
                ]))
            }
        })
        .collect();

    let list = List::new(items).highlight_style(theme.selected_row_style(focused));
    frame.render_stateful_widget(list, rows[1], list_state);
    Some(rows[1])
}

const IMAGE_EXTENSIONS: &[&str] = &["gif", "png", "jpg", "jpeg", "webp", "bmp"];

pub fn is_supported_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            IMAGE_EXTENSIONS
                .iter()
                .any(|allowed| ext.eq_ignore_ascii_case(allowed))
        })
}

fn shorten_home(path: &Path) -> String {
    let raw = sanitize_display(&path.to_string_lossy());
    if let Some(home) = std::env::var_os("HOME") {
        let home_str = home.to_string_lossy();
        if let Some(rest) = raw.strip_prefix(home_str.as_ref()) {
            return format!("~{rest}");
        }
    }
    raw
}

fn format_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1}M", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.0}K", bytes as f64 / 1024.0)
    } else {
        format!("{bytes}B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_file_browser_navigation_and_cursor_memory() {
        let root = std::env::temp_dir().join("sp404_tui_browser_test");
        let _ = fs::remove_dir_all(&root);
        let sub_a = root.join("alpha_drums");
        let sub_b = root.join("beta_synths");
        fs::create_dir_all(&sub_a).unwrap();
        fs::create_dir_all(&sub_b).unwrap();
        fs::write(sub_a.join("kick.wav"), b"RIFF").unwrap();
        fs::write(sub_a.join("notes.txt"), b"ignored").unwrap();

        let mut browser = FileBrowserState::new(root.clone(), BrowserFilter::Audio);
        // Should list directories only (alpha_drums, beta_synths) sorted alphabetically
        assert_eq!(browser.entries.len(), 2);
        assert_eq!(browser.entries[0].name, "alpha_drums");

        // Move to beta_synths, then back to alpha_drums, enter alpha_drums
        browser.move_down();
        assert_eq!(browser.selected_entry().unwrap().name, "beta_synths");
        browser.move_up();
        assert_eq!(browser.selected_entry().unwrap().name, "alpha_drums");

        assert!(browser.enter_selected().is_none());
        assert_eq!(browser.current_dir, sub_a);
        // Should filter to only kick.wav (not notes.txt)
        assert_eq!(browser.entries.len(), 1);
        assert_eq!(browser.entries[0].name, "kick.wav");

        // Navigate up -> remembers alpha_drums cursor
        browser.go_parent();
        assert_eq!(browser.current_dir, root);
        assert_eq!(browser.selected_entry().unwrap().name, "alpha_drums");

        let _ = fs::remove_dir_all(&root);
    }
}

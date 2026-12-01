//! Tabs: several views open at once, also several of the same tool.
//!
//! The views keep their state in the fields of [`App`] (`app.sync`,
//! `app.dupes`, …) and the view code works on those. Those fields hold the
//! state of the tab that is shown; every other tab keeps its own parked in
//! the tab. Showing another tab swaps the two, which is cheap and never
//! creates a view's state anew (creating Browse's lists the drives).
//!
//! An operation or a question belongs to the tab it was started from: when
//! it finishes, that tab is swapped in for its result, whichever is shown.

use std::mem;
use std::path::Path;

use egui::{Key, KeyboardShortcut, Modifiers, Ui, vec2};

use crate::app::{App, Level, View};
use crate::icons::Icon;
use crate::views::{backup, browse, dupes, merge, rename, similar, sync, vault};
use crate::{theme, widgets};

pub type TabId = u64;

/// A tab's view state while another tab is shown.
enum Parked {
    Sync(Box<sync::SyncView>),
    Backup(Box<backup::BackupView>),
    Vault(Box<vault::VaultView>),
    Browse(Box<browse::BrowseView>),
    Merge(Box<merge::MergeView>),
    Dupes(Box<dupes::DupesView>),
    Similar(Box<similar::SimilarView>),
    Rename(Box<rename::RenameView>),
    /// The settings live in the app.
    Settings,
}

impl Parked {
    fn new(view: View) -> Self {
        match view {
            View::Sync => Parked::Sync(Box::default()),
            View::Backup => Parked::Backup(Box::default()),
            View::Vault => Parked::Vault(Box::default()),
            View::Browse => Parked::Browse(Box::default()),
            View::Merge => Parked::Merge(Box::default()),
            View::Duplicates => Parked::Dupes(Box::default()),
            View::Similar => Parked::Similar(Box::default()),
            View::Rename => Parked::Rename(Box::default()),
            View::Settings => Parked::Settings,
        }
    }
}

pub struct Tab {
    pub id: TabId,
    pub view: View,
    /// The view's state while the tab isn't shown; while it is, whatever
    /// the app's field held before.
    parked: Parked,
    /// The tab's notice, likewise.
    notice: Option<(Level, String)>,
    /// When the tab was last chosen, to go back to the last one used.
    used: u64,
}

/// What opens after the frame: a tool's new tab, and what's filled in.
pub type Setup = Box<dyn FnOnce(&mut App)>;

#[derive(Default)]
pub struct Tabs {
    pub list: Vec<Tab>,
    /// The tab that is shown; its state is in the app's fields.
    pub active: Option<TabId>,
    next_id: TabId,
    clock: u64,
    /// Tabs to open once the view that asked for them is done drawing.
    pending: Vec<(View, Setup)>,
    /// The shown tab changed: scroll the row to it.
    reveal: bool,
}

impl Tabs {
    pub fn index(&self, id: TabId) -> Option<usize> {
        self.list.iter().position(|tab| tab.id == id)
    }

    pub fn active_view(&self) -> Option<View> {
        let id = self.active?;
        self.list
            .iter()
            .find(|tab| tab.id == id)
            .map(|tab| tab.view)
    }
}

/// A folder's name, or the whole path of a drive.
fn folder_name(path: &Path) -> Option<String> {
    if path.as_os_str().is_empty() {
        return None;
    }
    Some(match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => path.display().to_string(),
    })
}

impl App {
    /// Swaps the tab at `index` with the app's fields: in when it's out,
    /// out when it's in.
    fn exchange(&mut self, index: usize) {
        let tab = &mut self.tabs.list[index];
        mem::swap(&mut self.notice, &mut tab.notice);
        match &mut tab.parked {
            Parked::Sync(state) => mem::swap(&mut self.sync, state),
            Parked::Backup(state) => mem::swap(&mut self.backup, state),
            Parked::Vault(state) => mem::swap(&mut self.vault, state),
            Parked::Browse(state) => mem::swap(&mut self.browse, state),
            Parked::Merge(state) => mem::swap(&mut self.merge, state),
            Parked::Dupes(state) => mem::swap(&mut self.dupes, state),
            Parked::Similar(state) => mem::swap(&mut self.similar, state),
            Parked::Rename(state) => {
                mem::swap(&mut self.rename, state);
                // Another tab may have renamed since: the last rename is
                // the one on disk.
                self.rename.reread_journal();
            }
            Parked::Settings => {}
        }
    }

    /// Puts the tab's state into the app's fields; nothing else changes.
    fn swap_in(&mut self, id: TabId) {
        if self.tabs.active == Some(id) {
            return;
        }
        let Some(index) = self.tabs.index(id) else {
            return;
        };
        if let Some(active) = self.tabs.active.and_then(|id| self.tabs.index(id)) {
            self.exchange(active);
        }
        self.exchange(index);
        self.tabs.active = Some(id);
    }

    /// Shows the tab.
    pub fn activate(&mut self, id: TabId) {
        self.swap_in(id);
        if let Some(index) = self.tabs.index(id) {
            self.tabs.clock += 1;
            self.tabs.list[index].used = self.tabs.clock;
            self.tabs.reveal = true;
        }
    }

    /// Runs `f` with the tab's state in the app's fields, and shows again
    /// what was shown. Nothing runs when the tab is gone.
    pub fn with_tab(&mut self, id: Option<TabId>, f: impl FnOnce(&mut App)) {
        let Some(id) = id else {
            return f(self);
        };
        if self.tabs.index(id).is_none() {
            tracing::warn!("a result for a closed tab is dropped");
            return;
        }
        let shown = self.tabs.active;
        self.swap_in(id);
        f(self);
        if let Some(shown) = shown {
            self.swap_in(shown);
        }
    }

    /// Opens a new tab of `view` and shows it; Settings opens once.
    pub fn open(&mut self, view: View) -> TabId {
        if view == View::Settings
            && let Some(tab) = self.tabs.list.iter().find(|t| t.view == view)
        {
            let id = tab.id;
            self.activate(id);
            return id;
        }
        self.tabs.next_id += 1;
        let id = self.tabs.next_id;
        let at = self
            .tabs
            .active
            .and_then(|id| self.tabs.index(id))
            .map_or(self.tabs.list.len(), |i| i + 1);
        self.tabs.list.insert(
            at,
            Tab {
                id,
                view,
                parked: Parked::new(view),
                notice: None,
                used: 0,
            },
        );
        self.activate(id);
        id
    }

    /// Shows the tab of `view` used last, or opens one.
    pub fn show(&mut self, view: View) {
        if self.tabs.active_view() == Some(view) {
            return;
        }
        let last = self
            .tabs
            .list
            .iter()
            .filter(|tab| tab.view == view)
            .max_by_key(|tab| tab.used)
            .map(|tab| tab.id);
        match last {
            Some(id) => self.activate(id),
            None => {
                self.open(view);
            }
        }
    }

    /// Opens a new tab of `view` after this frame and fills it in with
    /// `setup`: for a view handing work to another while it's drawn.
    pub fn open_later(&mut self, view: View, setup: impl FnOnce(&mut App) + 'static) {
        self.tabs.pending.push((view, Box::new(setup)));
    }

    pub fn open_pending(&mut self) {
        for (view, setup) in mem::take(&mut self.tabs.pending) {
            self.open(view);
            setup(self);
        }
    }

    /// Whether the tab may close: not while its operation runs or its
    /// question is open.
    pub fn closable(&self, id: TabId) -> bool {
        self.task.as_ref().is_none_or(|task| task.tab != Some(id)) && self.confirm_tab != Some(id)
    }

    /// Closes the tab; the one used last before it is shown next.
    pub fn close(&mut self, id: TabId) {
        if !self.closable(id) {
            return;
        }
        let Some(index) = self.tabs.index(id) else {
            return;
        };
        if self.tabs.active == Some(id) {
            self.exchange(index);
            self.tabs.active = None;
        }
        self.tabs.list.remove(index);
        if self.tabs.active.is_none()
            && let Some(next) = self.tabs.list.iter().max_by_key(|tab| tab.used)
        {
            let next = next.id;
            self.activate(next);
        }
    }

    /// Shows the tab `step` places further, round.
    fn cycle(&mut self, step: isize) {
        let len = self.tabs.list.len() as isize;
        if len == 0 {
            return;
        }
        let here = self.tabs.active.and_then(|id| self.tabs.index(id));
        let next = here.map_or(0, |i| (i as isize + step).rem_euclid(len) as usize);
        let id = self.tabs.list[next].id;
        self.activate(id);
    }

    /// Ctrl+T, Ctrl+W, Ctrl+Tab and Ctrl+Shift+Tab, before a view sees
    /// the keys (Browse takes Tab for its other side).
    pub fn tab_keys(&mut self, ctx: &egui::Context) {
        if self.confirm.is_some() {
            return;
        }
        let (new, close, back, forth) = ctx.input_mut(|i| {
            let new = i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::T));
            let close = i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::W));
            let back = i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab);
            let forth = i.consume_key(Modifiers::CTRL, Key::Tab);
            (new, close, back, forth)
        });
        if new {
            self.open(self.tabs.active_view().unwrap_or(View::Browse));
        }
        if close && let Some(id) = self.tabs.active {
            self.close(id);
        }
        if back {
            self.cycle(-1);
        } else if forth {
            self.cycle(1);
        }
    }

    /// What the tab at `index` is about, beside its tool's name.
    fn subject(&self, index: usize) -> Option<String> {
        let tab = &self.tabs.list[index];
        let shown = self.tabs.active == Some(tab.id);
        macro_rules! state {
            ($field:ident, $parked:expr) => {
                if shown { &self.$field } else { &**$parked }
            };
        }
        match &tab.parked {
            Parked::Sync(s) => {
                let selected = state!(sync, s).selected;
                self.settings.pairs.get(selected).map(|p| p.name.clone())
            }
            Parked::Backup(s) => {
                let selected = state!(backup, s).selected;
                self.settings.backups.get(selected).map(|b| b.name.clone())
            }
            Parked::Vault(s) => folder_name(&state!(vault, s).root),
            Parked::Browse(s) => {
                let browse = state!(browse, s);
                folder_name(&browse.panes[browse.active].dir)
            }
            Parked::Merge(s) => folder_name(&state!(merge, s).target),
            Parked::Dupes(s) => folder_name(state!(dupes, s).folders.first()?),
            Parked::Similar(s) => folder_name(state!(similar, s).folders.first()?),
            Parked::Rename(s) => match state!(rename, s).files.len() {
                0 => None,
                n => Some(widgets::count(n, "file")),
            },
            Parked::Settings => None,
        }
        .filter(|s| !s.is_empty())
    }

    /// The name a tab goes by: the tool, and what it's about.
    pub fn tab_title(&self, id: TabId) -> String {
        let Some(index) = self.tabs.index(id) else {
            return String::new();
        };
        let view = self.tabs.list[index].view;
        match self.subject(index) {
            Some(subject) => format!("{} · {subject}", view.title()),
            None => view.title().to_owned(),
        }
    }

    /// The row of tabs above the view.
    pub fn tab_bar(&mut self, ui: &mut Ui) {
        let mut chosen = None;
        let mut closing = None;
        let running = self.task.as_ref().and_then(|task| task.tab);
        let view = self.tabs.active_view().unwrap_or(View::Browse);
        let mut new_tab = false;
        // The + at the right stays in reach however many tabs there are.
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            new_tab = widgets::icon_button(
                ui,
                true,
                Icon::Plus,
                &format!("New {} tab (Ctrl+T)", view.title()),
            )
            .clicked();
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                egui::ScrollArea::horizontal()
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            for index in 0..self.tabs.list.len() {
                                let id = self.tabs.list[index].id;
                                match self.tab_ui(ui, index, running == Some(id)) {
                                    TabAction::None => {}
                                    TabAction::Choose => chosen = Some(id),
                                    TabAction::Close => closing = Some(id),
                                }
                            }
                        });
                    });
            });
        });
        self.tabs.reveal = false;
        if new_tab {
            self.open(view);
        }
        if let Some(id) = chosen {
            self.activate(id);
        }
        if let Some(id) = closing {
            self.close(id);
        }
    }

    fn tab_ui(&self, ui: &mut Ui, index: usize, running: bool) -> TabAction {
        let tab = &self.tabs.list[index];
        let shown = self.tabs.active == Some(tab.id);
        let title = self.tab_title(tab.id);
        let font = egui::FontId::new(
            13.5,
            if shown {
                theme::semibold()
            } else {
                egui::FontFamily::Proportional
            },
        );
        let text_color = if shown {
            ui.visuals().strong_text_color()
        } else {
            ui.visuals().text_color()
        };
        let galley = ui
            .painter()
            .layout_no_wrap(title.clone(), font.clone(), text_color);
        // Icon, text, close button.
        let width = (galley.size().x + 70.0).clamp(110.0, 240.0);
        let (rect, response) = ui.allocate_exact_size(vec2(width, 34.0), egui::Sense::click());
        let closable = self.closable(tab.id);
        let close_rect =
            egui::Rect::from_center_size(rect.right_center() - vec2(16.0, 0.0), vec2(20.0, 20.0));
        let close = ui.interact(close_rect, response.id.with("close"), egui::Sense::click());
        let close = if closable {
            close.on_hover_text("Close (Ctrl+W)")
        } else {
            close.on_hover_text("Runs: cancel it first")
        };
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, shown, &title)
        });
        if shown && self.tabs.reveal {
            response.scroll_to_me(None);
        }

        let visuals = ui.visuals();
        let painter = ui.painter_at(rect);
        let rounding = egui::CornerRadius {
            nw: 7,
            ne: 7,
            sw: 0,
            se: 0,
        };
        if shown {
            painter.rect_filled(rect, rounding, visuals.panel_fill);
            let bar = egui::Rect::from_min_size(rect.left_top(), vec2(rect.width(), 2.5));
            painter.rect_filled(bar.shrink2(vec2(6.0, 0.0)), 1.0, theme::ACCENT);
        } else if response.hovered() || close.hovered() {
            painter.rect_filled(rect.shrink2(vec2(0.0, 3.0)), 7.0, theme::hover(visuals));
        }
        let icon_rect =
            egui::Rect::from_center_size(rect.left_center() + vec2(18.0, 0.0), vec2(16.0, 16.0));
        if running {
            egui::Spinner::new().size(14.0).paint_at(ui, icon_rect);
        } else {
            let color = if shown {
                theme::ACCENT
            } else {
                visuals.weak_text_color()
            };
            tab.view.icon().image(16.0, color).paint_at(ui, icon_rect);
        }
        // The title, cut before the close button.
        let room = close_rect.left() - (rect.left() + 32.0) - 4.0;
        let galley = if galley.size().x > room {
            let mut job = egui::text::LayoutJob::simple_singleline(title, font, text_color);
            job.wrap = egui::text::TextWrapping::truncate_at_width(room);
            ui.fonts_mut(|f| f.layout_job(job))
        } else {
            galley
        };
        painter.galley(
            egui::pos2(rect.left() + 32.0, rect.center().y - galley.size().y / 2.0),
            galley,
            text_color,
        );
        if shown || response.hovered() || close.hovered() {
            if close.hovered() && closable {
                painter.rect_filled(close_rect, 4.0, theme::hover(visuals));
            }
            let color = if closable {
                visuals.text_color()
            } else {
                visuals.weak_text_color().gamma_multiply(0.5)
            };
            Icon::Close.image(12.0, color).paint_at(
                ui,
                egui::Rect::from_center_size(close_rect.center(), vec2(12.0, 12.0)),
            );
        }

        if close.clicked() || response.middle_clicked() {
            TabAction::Close
        } else if response.clicked() {
            TabAction::Choose
        } else {
            TabAction::None
        }
    }
}

enum TabAction {
    None,
    Choose,
    Close,
}

#[cfg(test)]
mod tests {
    #[test]
    fn folder_names() {
        use super::folder_name;
        use std::path::Path;
        assert_eq!(folder_name(Path::new("")), None);
        assert_eq!(
            folder_name(Path::new("/a/Photos")).as_deref(),
            Some("Photos")
        );
        assert_eq!(folder_name(Path::new("/")).as_deref(), Some("/"));
    }
}

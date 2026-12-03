use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use egui::{
    Align, CentralPanel, Color32, Key, KeyboardShortcut, Layout, Modifiers, Panel, PointerButton,
    Rangef, RichText, ScrollArea, Theme, Ui, ViewportCommand,
};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};

use crate::doc::Document;
use crate::fonts::{self, FontCaps};
use crate::mermaid::MermaidRenderer;
use crate::render::{self, Action, DocCache, Palette, Renderer};
use crate::tree::{self, Node};
use crate::viewer::DiagramViewer;

const MAX_CONTENT_WIDTH: f32 = 860.0;
const RELOAD_DEBOUNCE: Duration = Duration::from_millis(80);
const RESCAN_DEBOUNCE: Duration = Duration::from_millis(300);

const OPEN_FILE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::O);
const OPEN_FOLDER: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::O);
const TOGGLE_SIDEBAR: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::B);
const TOGGLE_OUTLINE: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::B);
const TOGGLE_THEME: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::T);
const RELOAD: KeyboardShortcut = KeyboardShortcut::new(Modifiers::NONE, Key::F5);
const BACK: KeyboardShortcut = KeyboardShortcut::new(Modifiers::ALT, Key::ArrowLeft);
const FORWARD: KeyboardShortcut = KeyboardShortcut::new(Modifiers::ALT, Key::ArrowRight);

struct Shortcuts {
    open_file: bool,
    open_folder: bool,
    sidebar: bool,
    outline: bool,
    theme: bool,
    reload: bool,
    back: bool,
    forward: bool,
}

struct OpenDoc {
    path: PathBuf,
    doc: Document,
    error: Option<String>,
    parse_time: Duration,
}

pub struct FolioApp {
    caps: FontCaps,
    root: Option<PathBuf>,
    tree: Vec<Node>,
    filter: String,
    current: Option<OpenDoc>,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    show_sidebar: bool,
    show_outline: bool,
    cache: DocCache,
    mermaid: MermaidRenderer,
    scroll_to_anchor: Option<String>,
    watcher: Option<RecommendedWatcher>,
    /// `watch()` walks the whole tree before it returns. That runs on a background thread so a
    /// large folder cannot freeze the window long enough for the compositor to kill the process.
    pending_watch: Option<Receiver<notify::Result<RecommendedWatcher>>>,
    fs_events: Receiver<notify::Result<notify::Event>>,
    fs_sender: std::sync::mpsc::Sender<notify::Result<notify::Event>>,
    reload_at: Option<Instant>,
    rescan_at: Option<Instant>,
    status: Option<String>,
    viewer: Option<DiagramViewer>,
}

impl FolioApp {
    pub fn new(cc: &eframe::CreationContext<'_>, initial: Option<PathBuf>) -> Self {
        let ctx = &cc.egui_ctx;
        let caps = fonts::install(ctx);
        egui_extras::install_image_loaders(ctx);
        ctx.all_styles_mut(|style| {
            style.spacing.scroll.floating = true;
            style.interaction.selectable_labels = true;
        });

        let (fs_sender, fs_events) = channel();
        let mut app = Self {
            caps,
            root: None,
            tree: Vec::new(),
            filter: String::new(),
            current: None,
            back: Vec::new(),
            forward: Vec::new(),
            show_sidebar: false,
            show_outline: false,
            cache: DocCache::default(),
            mermaid: MermaidRenderer::new(ctx.clone()),
            scroll_to_anchor: None,
            watcher: None,
            pending_watch: None,
            fs_events,
            fs_sender,
            reload_at: None,
            rescan_at: None,
            status: None,
            viewer: None,
        };
        if let Some(path) = initial {
            app.open_path(ctx, &path);
        }
        app
    }

    /// Opens a file or folder from the command line, a dialog, or drag-and-drop.
    fn open_path(&mut self, ctx: &egui::Context, path: &Path) {
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        if path.is_dir() {
            self.set_root(ctx, &path, true);
            self.show_sidebar = true;
            if let Some(first) = default_document(&self.tree) {
                self.navigate(ctx, first);
            }
        } else {
            let in_root = self
                .root
                .as_ref()
                .is_some_and(|root| path.starts_with(root));
            if !in_root && let Some(parent) = path.parent() {
                // A single file only needs its own directory. Recursing from here would walk
                // every subdirectory of the parent (often the whole home Documents tree).
                self.set_root(ctx, parent, false);
                self.show_sidebar = false;
            }
            self.navigate(ctx, path);
        }
    }

    fn set_root(&mut self, ctx: &egui::Context, root: &Path, recursive: bool) {
        self.root = Some(root.to_path_buf());
        self.tree = tree::scan(root);
        self.filter.clear();
        self.start_watcher(ctx, root, recursive);
    }

    fn start_watcher(&mut self, ctx: &egui::Context, root: &Path, recursive: bool) {
        // Dropping a watcher sends a shutdown to its thread and waits. Do that before starting
        // another walk so two recursive watches are not registered at once.
        self.watcher = None;
        self.pending_watch = None;

        let sender = self.fs_sender.clone();
        let repaint = ctx.clone();
        let root = root.to_path_buf();
        let mode = if recursive {
            RecursiveMode::Recursive
        } else {
            RecursiveMode::NonRecursive
        };
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("folio-watch".into())
            .spawn(move || {
                let notify = repaint.clone();
                let watcher = notify::recommended_watcher(move |event| {
                    let _ = sender.send(event);
                    notify.request_repaint();
                })
                .and_then(|mut watcher| {
                    watcher.watch(&root, mode)?;
                    Ok(watcher)
                });
                let _ = tx.send(watcher);
                repaint.request_repaint();
            })
            .is_ok();
        if spawned {
            self.pending_watch = Some(rx);
        } else {
            self.status = Some("Live reload unavailable: failed to start watcher".into());
        }
    }

    fn poll_watch(&mut self) {
        let message = {
            let Some(rx) = &self.pending_watch else {
                return;
            };
            rx.try_recv()
        };
        match message {
            Ok(Ok(watcher)) => {
                self.watcher = Some(watcher);
                self.pending_watch = None;
            }
            Ok(Err(error)) => {
                self.status = Some(format!("Live reload unavailable: {error}"));
                self.pending_watch = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.pending_watch = None;
            }
        }
    }

    fn navigate(&mut self, ctx: &egui::Context, path: PathBuf) {
        if let Some(current) = &self.current {
            if current.path == path {
                return;
            }
            self.back.push(current.path.clone());
            self.forward.clear();
        }
        self.load(ctx, path);
    }

    fn go_back(&mut self, ctx: &egui::Context) {
        if let Some(path) = self.back.pop() {
            if let Some(current) = &self.current {
                self.forward.push(current.path.clone());
            }
            self.load(ctx, path);
        }
    }

    fn go_forward(&mut self, ctx: &egui::Context) {
        if let Some(path) = self.forward.pop() {
            if let Some(current) = &self.current {
                self.back.push(current.path.clone());
            }
            self.load(ctx, path);
        }
    }

    fn load(&mut self, ctx: &egui::Context, path: PathBuf) {
        let started = Instant::now();
        let (doc, error) = match std::fs::read_to_string(&path) {
            Ok(source) => (Document::parse(&source), None),
            Err(e) => (Document::default(), Some(e.to_string())),
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        ctx.send_viewport_cmd(ViewportCommand::Title(format!("{name} — Folio")));
        if self.current.as_ref().is_none_or(|c| c.path != path) {
            self.viewer = None;
        }
        self.cache = DocCache::default();
        self.status = None;
        self.current = Some(OpenDoc {
            path,
            doc,
            error,
            parse_time: started.elapsed(),
        });
    }

    fn reload(&mut self, ctx: &egui::Context) {
        if let Some(path) = self.current.as_ref().map(|c| c.path.clone()) {
            self.load(ctx, path);
        }
    }

    fn process_fs_events(&mut self, ctx: &egui::Context) {
        let current = self.current.as_ref().map(|c| c.path.clone());
        while let Ok(event) = self.fs_events.try_recv() {
            let Ok(event) = event else { continue };
            if event.kind.is_access() {
                continue;
            }
            let now = Instant::now();
            if current
                .as_ref()
                .is_some_and(|current| event.paths.iter().any(|p| p == current))
            {
                self.reload_at = Some(now + RELOAD_DEBOUNCE);
            }
            if event.kind.is_create()
                || event.kind.is_remove()
                || matches!(
                    event.kind,
                    notify::EventKind::Modify(notify::event::ModifyKind::Name(_))
                )
            {
                self.rescan_at = Some(now + RESCAN_DEBOUNCE);
            }
        }

        let now = Instant::now();
        if let Some(at) = self.reload_at {
            if now >= at {
                self.reload_at = None;
                self.reload(ctx);
            } else {
                ctx.request_repaint_after(at - now);
            }
        }
        if let Some(at) = self.rescan_at {
            if now >= at {
                self.rescan_at = None;
                if let Some(root) = &self.root {
                    self.tree = tree::scan(root);
                }
            } else {
                ctx.request_repaint_after(at - now);
            }
        }
    }

    fn handle_input(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if let Some(path) = dropped.first() {
            self.open_path(ctx, path);
        }

        let pressed = ctx.input_mut(|i| Shortcuts {
            // Shift variants must be consumed before their unshifted counterparts.
            open_folder: i.consume_shortcut(&OPEN_FOLDER),
            outline: i.consume_shortcut(&TOGGLE_OUTLINE),
            open_file: i.consume_shortcut(&OPEN_FILE),
            sidebar: i.consume_shortcut(&TOGGLE_SIDEBAR),
            theme: i.consume_shortcut(&TOGGLE_THEME),
            reload: i.consume_shortcut(&RELOAD),
            back: i.consume_shortcut(&BACK) || i.pointer.button_pressed(PointerButton::Extra1),
            forward: i.consume_shortcut(&FORWARD)
                || i.pointer.button_pressed(PointerButton::Extra2),
        });
        let Shortcuts {
            open_file,
            open_folder,
            sidebar,
            outline,
            theme,
            reload,
            back,
            forward,
        } = pressed;

        if open_file {
            self.pick_file(ctx);
        }
        if open_folder {
            self.pick_folder(ctx);
        }
        if sidebar {
            self.show_sidebar = !self.show_sidebar;
        }
        if outline {
            self.show_outline = !self.show_outline;
        }
        if theme {
            toggle_theme(ctx);
        }
        if reload {
            self.reload(ctx);
        }
        if back {
            self.go_back(ctx);
        }
        if forward {
            self.go_forward(ctx);
        }
    }

    fn pick_file(&mut self, ctx: &egui::Context) {
        let mut dialog = rfd::FileDialog::new().add_filter("Markdown", &["md", "markdown", "mdx"]);
        if let Some(root) = &self.root {
            dialog = dialog.set_directory(root);
        }
        if let Some(path) = dialog.pick_file() {
            self.open_path(ctx, &path);
        }
    }

    fn pick_folder(&mut self, ctx: &egui::Context) {
        if let Some(path) = rfd::FileDialog::new().pick_folder() {
            self.open_path(ctx, &path);
        }
    }

    fn open_link(&mut self, ctx: &egui::Context, url: &str) {
        if let Some(anchor) = url.strip_prefix('#') {
            self.scroll_to_anchor = Some(render::percent_decode(anchor).to_lowercase());
            return;
        }
        if url.contains("://") || url.starts_with("mailto:") {
            if let Err(e) = open::that_detached(url) {
                self.status = Some(format!("Couldn't open {url}: {e}"));
            }
            return;
        }

        let (path_part, anchor) = url.split_once('#').unwrap_or((url, ""));
        let base = self
            .current
            .as_ref()
            .and_then(|c| c.path.parent().map(Path::to_path_buf))
            .or_else(|| self.root.clone())
            .unwrap_or_default();
        let target = base.join(render::percent_decode(path_part));
        let target = target.canonicalize().unwrap_or(target);

        if !target.exists() {
            self.status = Some(format!("Not found: {}", target.display()));
        } else if tree::is_markdown(&target) {
            self.navigate(ctx, target);
            if !anchor.is_empty() {
                self.scroll_to_anchor = Some(render::percent_decode(anchor).to_lowercase());
            }
        } else if let Err(e) = open::that_detached(&target) {
            self.status = Some(format!("Couldn't open {}: {e}", target.display()));
        }
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.spacing_mut().button_padding = egui::vec2(8.0, 4.0);
            if ui
                .selectable_label(self.show_sidebar, "☰")
                .on_hover_text("Toggle files (Ctrl+B)")
                .clicked()
            {
                self.show_sidebar = !self.show_sidebar;
            }
            if ui
                .add_enabled(!self.back.is_empty(), egui::Button::new("⏴"))
                .on_hover_text("Back (Alt+←)")
                .clicked()
            {
                self.go_back(&ctx);
            }
            if ui
                .add_enabled(!self.forward.is_empty(), egui::Button::new("⏵"))
                .on_hover_text("Forward (Alt+→)")
                .clicked()
            {
                self.go_forward(&ctx);
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .selectable_label(self.show_outline, "≡")
                    .on_hover_text("Toggle outline (Ctrl+Shift+B)")
                    .clicked()
                {
                    self.show_outline = !self.show_outline;
                }
                let theme_icon = if ui.visuals().dark_mode {
                    "☀"
                } else {
                    "🌙"
                };
                if ui
                    .button(theme_icon)
                    .on_hover_text("Toggle theme (Ctrl+T)")
                    .clicked()
                {
                    toggle_theme(&ctx);
                }
                ui.menu_button("Open", |ui| {
                    if ui.button("File…   Ctrl+O").clicked() {
                        ui.close();
                        self.pick_file(&ctx);
                    }
                    if ui.button("Folder…   Ctrl+Shift+O").clicked() {
                        ui.close();
                        self.pick_folder(&ctx);
                    }
                });

                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if let Some(current) = &self.current {
                        let name = current
                            .path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        ui.add_space(8.0);
                        ui.label(RichText::new(name).strong());
                    }
                });
            });
        });
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        ui.add_space(6.0);
        if let Some(root) = &self.root {
            let name = root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| root.display().to_string());
            ui.label(RichText::new(name).strong())
                .on_hover_text(root.display().to_string());
        }
        ui.add(
            egui::TextEdit::singleline(&mut self.filter)
                .hint_text("Filter files…")
                .desired_width(f32::INFINITY),
        );
        ui.add_space(4.0);

        let current = self.current.as_ref().map(|c| c.path.clone());
        let mut clicked = None;
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if self.tree.is_empty() {
                ui.label(RichText::new("No Markdown files").weak());
            } else if self.filter.trim().is_empty() {
                tree_ui(ui, &self.tree, current.as_deref(), &mut clicked);
            } else {
                let needle = self.filter.trim().to_lowercase();
                let root = self.root.clone().unwrap_or_default();
                filtered_ui(
                    ui,
                    &self.tree,
                    &root,
                    &needle,
                    current.as_deref(),
                    &mut clicked,
                );
            }
        });
        if let Some(path) = clicked {
            self.navigate(&ctx, path);
        }
    }

    fn outline(&mut self, ui: &mut Ui) {
        let Some(current) = &self.current else { return };
        ui.add_space(6.0);
        ui.label(RichText::new("On this page").strong());
        ui.add_space(4.0);
        let mut target = None;
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for entry in current.doc.outline.iter().filter(|e| e.level <= 4) {
                ui.horizontal(|ui| {
                    ui.add_space((entry.level.saturating_sub(1)) as f32 * 12.0);
                    let text = RichText::new(&entry.text).size(13.0);
                    let text = if entry.level == 1 {
                        text.strong()
                    } else {
                        text
                    };
                    if ui.add(egui::Button::new(text).frame(false)).clicked() {
                        target = Some(entry.slug.clone());
                    }
                });
            }
        });
        if target.is_some() {
            self.scroll_to_anchor = target;
        }
    }

    fn content(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let Some(current) = &self.current else {
            self.welcome(ui);
            return;
        };
        if let Some(error) = &current.error {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new(format!("Couldn't read {}: {error}", current.path.display()))
                        .color(Color32::from_rgb(0xe0, 0x6c, 0x75)),
                );
            });
            return;
        }

        let dark = ui.visuals().dark_mode;
        let palette = Palette::new(dark);
        let base_dir = current
            .path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let mut renderer = Renderer {
            palette: &palette,
            caps: self.caps,
            dark,
            base_dir: &base_dir,
            cache: &mut self.cache,
            mermaid: &mut self.mermaid,
            scroll_to_anchor: &mut self.scroll_to_anchor,
            wide: Rangef::EVERYTHING,
            actions: Vec::new(),
        };

        // Vertical-only + max_width: wide tables/diagrams paint outside the text column
        // but must not grow a document-level horizontal scrollbar that fights table panning.
        let panel_width = ui.available_width();
        ScrollArea::vertical()
            .id_salt(&current.path)
            .auto_shrink([false, false])
            .max_width(panel_width)
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
            .show(ui, |ui| {
                let full = ui.available_width();
                ui.set_max_width(full);
                let left = ui.max_rect().left();
                renderer.wide = Rangef::new(left + 24.0, left + full - 24.0);
                let width = full.min(MAX_CONTENT_WIDTH) - 48.0;
                let pad = ((full - width) / 2.0).max(24.0);
                ui.add_space(28.0);
                ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
                    ui.set_max_width(full);
                    ui.add_space(pad);
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        ui.set_max_width(width);
                        renderer.document(ui, &current.doc);
                    });
                });
                ui.add_space(96.0);
            });

        let actions = std::mem::take(&mut renderer.actions);
        for action in actions {
            match action {
                Action::OpenLink(url) => self.open_link(&ctx, &url),
                Action::OpenDiagram { texture, size } => {
                    self.viewer = Some(DiagramViewer::new(texture, size));
                }
            }
        }
    }

    fn welcome(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.3);
            ui.label(RichText::new("Folio").size(40.0).strong());
            ui.add_space(8.0);
            ui.label(RichText::new("A fast, native Markdown reader").weak());
            ui.add_space(24.0);
            if ui.button("Open folder…  (Ctrl+Shift+O)").clicked() {
                self.pick_folder(&ctx);
            }
            ui.add_space(6.0);
            if ui.button("Open file…  (Ctrl+O)").clicked() {
                self.pick_file(&ctx);
            }
            ui.add_space(16.0);
            ui.label(RichText::new("…or drop a file or folder here").weak());
        });
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let small = |text: String| RichText::new(text).size(12.0).weak();
            if let Some(current) = &self.current {
                let shown = self
                    .root
                    .as_ref()
                    .and_then(|root| current.path.strip_prefix(root).ok())
                    .unwrap_or(&current.path);
                ui.label(small(shown.display().to_string()));
                ui.separator();
                ui.label(small(format!("{} words", current.doc.word_count)));
                ui.separator();
                ui.label(small(format!(
                    "parsed in {:.2} ms",
                    current.parse_time.as_secs_f64() * 1000.0
                )));
            }
            if let Some(status) = &self.status {
                ui.separator();
                ui.label(
                    RichText::new(status)
                        .size(12.0)
                        .color(Color32::from_rgb(0xe0, 0x9c, 0x45)),
                );
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let zoom = ui.ctx().zoom_factor();
                ui.label(small(format!("{:.0}%", zoom * 100.0)))
                    .on_hover_text("Ctrl+= / Ctrl+- / Ctrl+0");
            });
        });
    }
}

impl eframe::App for FolioApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_watch();
        self.mermaid.poll(&ctx);
        self.process_fs_events(&ctx);
        self.handle_input(&ctx);

        Panel::top("toolbar").show(ui, |ui| {
            ui.add_space(4.0);
            self.toolbar(ui);
            ui.add_space(4.0);
        });
        Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        if self.show_sidebar {
            Panel::left("files")
                .resizable(true)
                .default_size(250.0)
                .show(ui, |ui| self.sidebar(ui));
        }
        if self.show_outline && self.current.is_some() {
            Panel::right("outline")
                .resizable(true)
                .default_size(240.0)
                .show(ui, |ui| self.outline(ui));
        }

        let fill = Palette::new(ui.visuals().dark_mode).page_bg;
        CentralPanel::default()
            .frame(
                egui::Frame::central_panel(ui.style())
                    .fill(fill)
                    .inner_margin(0),
            )
            .show(ui, |ui| self.content(ui));

        if let Some(viewer) = &mut self.viewer
            && !viewer.show(&ctx, &Palette::new(ctx.theme() == Theme::Dark))
        {
            self.viewer = None;
        }
    }
}

fn toggle_theme(ctx: &egui::Context) {
    let next = if ctx.theme() == Theme::Dark {
        Theme::Light
    } else {
        Theme::Dark
    };
    ctx.set_theme(next);
}

/// README/index first, otherwise the first file in tree order.
fn default_document(nodes: &[Node]) -> Option<PathBuf> {
    let preferred = nodes.iter().find_map(|node| match node {
        Node::File { name, path } => {
            let lower = name.to_lowercase();
            (lower.starts_with("readme") || lower.starts_with("index")).then(|| path.clone())
        }
        Node::Dir { .. } => None,
    });
    preferred.or_else(|| first_file(nodes))
}

fn first_file(nodes: &[Node]) -> Option<PathBuf> {
    nodes.iter().find_map(|node| match node {
        Node::File { path, .. } => Some(path.clone()),
        Node::Dir { children, .. } => first_file(children),
    })
}

fn display_name(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

fn contains_path(nodes: &[Node], target: &Path) -> bool {
    nodes.iter().any(|node| match node {
        Node::File { path, .. } => path == target,
        Node::Dir { children, .. } => contains_path(children, target),
    })
}

fn tree_ui(ui: &mut Ui, nodes: &[Node], current: Option<&Path>, clicked: &mut Option<PathBuf>) {
    for node in nodes {
        match node {
            Node::Dir {
                name,
                path,
                children,
            } => {
                let open = current.is_some_and(|c| contains_path(children, c));
                egui::CollapsingHeader::new(name.as_str())
                    .id_salt(path)
                    .default_open(open)
                    .show(ui, |ui| tree_ui(ui, children, current, clicked));
            }
            Node::File { name, path } => {
                let selected = current == Some(path.as_path());
                if ui
                    .selectable_label(selected, display_name(name))
                    .on_hover_text(name)
                    .clicked()
                {
                    *clicked = Some(path.clone());
                }
            }
        }
    }
}

fn filtered_ui(
    ui: &mut Ui,
    nodes: &[Node],
    root: &Path,
    needle: &str,
    current: Option<&Path>,
    clicked: &mut Option<PathBuf>,
) {
    for node in nodes {
        match node {
            Node::Dir { children, .. } => filtered_ui(ui, children, root, needle, current, clicked),
            Node::File { name, path } => {
                if !name.to_lowercase().contains(needle) {
                    continue;
                }
                let relative = path.strip_prefix(root).unwrap_or(path);
                let selected = current == Some(path.as_path());
                if ui
                    .selectable_label(selected, relative.display().to_string())
                    .clicked()
                {
                    *clicked = Some(path.clone());
                }
            }
        }
    }
}

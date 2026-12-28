use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use egui::{
    Align, Align2, Button, Color32, ComboBox, CornerRadius, FontData, FontDefinitions, FontFamily,
    FontId, Frame, Label, Layout, Margin, RichText, ScrollArea, Stroke, TextEdit, TextureHandle,
    TextureOptions, Ui, Vec2,
};
use image::AnimationDecoder;
use serde_json::Value;

use crate::desktop;
use crate::games;
use crate::ggntw::GgNetworkManager;
use crate::jobs::{Auth, Bridge, DownloadItem, Events, LoginResult, RunResult};
use crate::settings::Settings;
use crate::steamcmd::SteamCmdManager;
use crate::util;
use crate::workshop_api;

const BG: Color32 = Color32::from_rgb(0x1b, 0x28, 0x38);
const HEADER_BG: Color32 = Color32::from_rgb(0x14, 0x18, 0x1f);
const TOOLBAR_BG: Color32 = Color32::from_rgb(0x17, 0x21, 0x2e);
const CARD_BG: Color32 = Color32::from_rgb(0x16, 0x20, 0x2d);
const CARD_ALT: Color32 = Color32::from_rgb(0x1f, 0x2d, 0x3d);
const INPUT_BG: Color32 = Color32::from_rgb(0x0f, 0x17, 0x22);
const BORDER_SUBTLE: Color32 = Color32::from_rgb(0x23, 0x36, 0x4a);
const BORDER: Color32 = Color32::from_rgb(0x2e, 0x4a, 0x64);
const BTN_BG: Color32 = Color32::from_rgb(0x23, 0x35, 0x48);
const BTN_HOVER: Color32 = Color32::from_rgb(0x2c, 0x43, 0x5b);
const BTN_ACTIVE: Color32 = Color32::from_rgb(0x34, 0x52, 0x70);
const TEXT: Color32 = Color32::from_rgb(0xf2, 0xf6, 0xfa);
const MUTED: Color32 = Color32::from_rgb(0xa4, 0xb5, 0xc6);
const DIM: Color32 = Color32::from_rgb(0x6f, 0x80, 0x92);
const ACCENT: Color32 = Color32::from_rgb(0xa4, 0xd0, 0x07);
const ACCENT_DARK: Color32 = Color32::from_rgb(0x12, 0x1b, 0x04);
const GREEN: Color32 = Color32::from_rgb(0xa4, 0xd0, 0x07);
const RED: Color32 = Color32::from_rgb(0xe0, 0x5a, 0x52);
const BLUE: Color32 = Color32::from_rgb(0x66, 0xc0, 0xf4);
const YELLOW: Color32 = Color32::from_rgb(0xd9, 0xb4, 0x5a);
const LOG_TEXT: Color32 = Color32::from_rgb(0xa4, 0xb5, 0xc6);
const PREVIEW_MAX: u32 = 320;
const MAX_LOG_LINES: usize = 4000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Single,
    Batch,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RunKind {
    Single,
    Batch,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResolvePurpose {
    Single,
    Queue,
}

enum ResolveJob {
    Item {
        purpose: ResolvePurpose,
        token: u64,
        fileid: u64,
        appid: Option<u64>,
    },
    Titles {
        appid: Option<u64>,
        fileids: Vec<u64>,
    },
}

struct PreviewJob {
    fileid: u64,
    url: String,
}

struct Resolved {
    purpose: ResolvePurpose,
    token: u64,
    fileid: u64,
    appid: Option<u64>,
    title: Option<String>,
    description: String,
    preview_url: String,
    is_collection: bool,
    children: Vec<u64>,
    resolve_error: Option<String>,
    detail_error: Option<String>,
}

struct ItemMeta {
    fileid: u64,
    appid: Option<u64>,
    title: Option<String>,
    description: String,
    preview_url: String,
}

enum BridgeReply {
    Login(Option<(String, String)>),
    Guard(Option<String>),
}

enum AppEvent {
    Log(String),
    Status {
        id: u64,
        status: String,
        detail: String,
        progress: Option<f32>,
    },
    Resolved(Resolved),
    Titles(Vec<ItemMeta>),
    Preview {
        fileid: u64,
        decoded: DecodedPreview,
    },
    PreviewFailed {
        fileid: u64,
    },
    LoginPrompt {
        suggested: String,
        reply: Sender<BridgeReply>,
    },
    GuardPrompt {
        reply: Sender<BridgeReply>,
    },
    LoginDone(LoginResult),
    Finished {
        kind: RunKind,
        result: RunResult,
    },
}

struct ChannelEvents {
    tx: Sender<AppEvent>,
    ctx: egui::Context,
}

impl Events for ChannelEvents {
    fn log(&self, text: String) {
        let _ = self.tx.send(AppEvent::Log(text));
        self.ctx.request_repaint();
    }

    fn status(&self, item_id: u64, status: &str, detail: String, progress: Option<f32>) {
        let _ = self.tx.send(AppEvent::Status {
            id: item_id,
            status: status.to_string(),
            detail,
            progress,
        });
        self.ctx.request_repaint();
    }
}

struct UiBridge {
    tx: Sender<AppEvent>,
    ctx: egui::Context,
}

impl Bridge for UiBridge {
    fn ask_login(&self, suggested: &str, cancel: &AtomicBool) -> Option<(String, String)> {
        let (reply_tx, reply_rx) = mpsc::channel();
        if self
            .tx
            .send(AppEvent::LoginPrompt {
                suggested: suggested.to_string(),
                reply: reply_tx,
            })
            .is_err()
        {
            return None;
        }
        self.ctx.request_repaint();
        loop {
            if cancel.load(Ordering::SeqCst) {
                return None;
            }
            match reply_rx.recv_timeout(Duration::from_millis(150)) {
                Ok(BridgeReply::Login(value)) => return value,
                Ok(BridgeReply::Guard(_)) => {}
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
    }

    fn ask_guard(&self, cancel: &AtomicBool) -> Option<String> {
        let (reply_tx, reply_rx) = mpsc::channel();
        if self
            .tx
            .send(AppEvent::GuardPrompt { reply: reply_tx })
            .is_err()
        {
            return None;
        }
        self.ctx.request_repaint();
        loop {
            if cancel.load(Ordering::SeqCst) {
                return None;
            }
            match reply_rx.recv_timeout(Duration::from_millis(150)) {
                Ok(BridgeReply::Guard(value)) => return value,
                Ok(BridgeReply::Login(_)) => {}
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
    }
}

struct QueueItem {
    id: u64,
    appid: u64,
    fileid: u64,
    title: String,
    description: String,
    preview_url: String,
    status: String,
    detail: String,
    progress: Option<f32>,
    cancel: Arc<AtomicBool>,
    kill: Arc<AtomicBool>,
}

impl QueueItem {
    fn download(&self) -> DownloadItem {
        DownloadItem {
            id: self.id,
            appid: self.appid,
            fileid: self.fileid,
            title: self.title.clone(),
            cancel: self.cancel.clone(),
            kill: self.kill.clone(),
        }
    }
}

struct LoginPromptState {
    suggested: String,
    username: String,
    password: String,
    error: Option<String>,
    reply: Option<Sender<BridgeReply>>,
    manual: bool,
}

struct GuardPromptState {
    code: String,
    error: Option<String>,
    reply: Sender<BridgeReply>,
}

struct AccountDraft {
    username: String,
    output_dir: String,
    anonymous: bool,
    auto_open: bool,
    provider: String,
}

impl AccountDraft {
    fn from_settings(settings: &Settings) -> Self {
        Self {
            username: settings.username.clone(),
            output_dir: settings.output_dir.clone(),
            anonymous: settings.anonymous,
            auto_open: settings.auto_open,
            provider: settings.provider.clone(),
        }
    }
}

enum PreviewData {
    Image(TextureHandle),
    Gif {
        frames: Vec<TextureHandle>,
        delays: Vec<Duration>,
        started: Instant,
    },
    None,
}

enum DecodedPreview {
    Image(egui::ColorImage),
    Gif {
        frames: Vec<egui::ColorImage>,
        delays: Vec<Duration>,
    },
}

enum RowAction {
    Cancel(u64),
    Remove(u64),
    MoveUp(u64),
    MoveDown(u64),
}

struct ActiveRun {
    running: bool,
    stop: Arc<AtomicBool>,
}

pub struct WorkshopApp {
    project: PathBuf,
    settings: Settings,
    settings_dirty: bool,
    settings_saved_at: Instant,
    ctx: egui::Context,
    tx: Sender<AppEvent>,
    rx: Receiver<AppEvent>,
    resolve_tx: Sender<ResolveJob>,
    preview_tx: Sender<PreviewJob>,
    items: Vec<QueueItem>,
    next_id: u64,
    single_item: Option<QueueItem>,
    single_run: ActiveRun,
    single_resolving: bool,
    single_resolve_token: u64,
    single_progress: Option<f32>,
    single_message: String,
    single_status: String,
    queue_run: ActiveRun,
    login_running: bool,
    login_cancel: Arc<AtomicBool>,
    login_dialog: Option<LoginPromptState>,
    guard_dialog: Option<GuardPromptState>,
    settings_open: bool,
    settings_draft: AccountDraft,
    game_picker_open: bool,
    game_search: String,
    item_input: String,
    batch_input: String,
    game_input: String,
    focus_item: bool,
    previews: HashMap<u64, Arc<PreviewData>>,
    preview_requested: HashSet<u64>,
    log: Vec<String>,
    tab: Tab,
    notice: Option<(String, Instant)>,
    clipboard: Option<arboard::Clipboard>,
    last_clip: String,
    last_clip_poll: Instant,
    logo: Option<TextureHandle>,
    closing: Option<Instant>,
    show_log: bool,
}

impl WorkshopApp {
    pub fn new(cc: &eframe::CreationContext<'_>, project: PathBuf, settings: Settings) -> Self {
        setup_fonts(&cc.egui_ctx);
        setup_style(&cc.egui_ctx);

        let ctx = cc.egui_ctx.clone();
        let (tx, rx) = mpsc::channel();
        let (resolve_tx, resolve_rx) = mpsc::channel::<ResolveJob>();
        let (preview_tx, preview_rx) = mpsc::channel::<PreviewJob>();
        let resolve_rx = Arc::new(Mutex::new(resolve_rx));
        let preview_rx = Arc::new(Mutex::new(preview_rx));

        for index in 0..3 {
            spawn_resolve_worker(
                tx.clone(),
                ctx.clone(),
                resolve_rx.clone(),
                format!("resolve-{index}"),
            );
        }
        for index in 0..2 {
            spawn_preview_worker(
                tx.clone(),
                ctx.clone(),
                preview_rx.clone(),
                format!("preview-{index}"),
            );
        }

        let logo = load_logo(&ctx);
        let mut clipboard = arboard::Clipboard::new().ok();
        let last_clip = clipboard
            .as_mut()
            .and_then(|clipboard| clipboard.get_text().ok())
            .unwrap_or_default();

        let startup = vec![
            format!("[app] WorkshopDL {} ready", env!("CARGO_PKG_VERSION")),
            format!("[app] data folder: {}", project.display()),
            format!("[app] provider: {}", provider_label(&settings.provider)),
        ];

        Self {
            project,
            settings,
            settings_dirty: false,
            settings_saved_at: Instant::now(),
            ctx,
            tx,
            rx,
            resolve_tx,
            preview_tx,
            items: Vec::new(),
            next_id: 0,
            single_item: None,
            single_run: ActiveRun {
                running: false,
                stop: Arc::new(AtomicBool::new(false)),
            },
            single_resolving: false,
            single_resolve_token: 0,
            single_progress: None,
            single_message: String::new(),
            single_status: "idle".to_string(),
            queue_run: ActiveRun {
                running: false,
                stop: Arc::new(AtomicBool::new(false)),
            },
            login_running: false,
            login_cancel: Arc::new(AtomicBool::new(false)),
            login_dialog: None,
            guard_dialog: None,
            settings_open: false,
            settings_draft: AccountDraft::from_settings(&Settings::default()),
            game_picker_open: false,
            game_search: String::new(),
            item_input: String::new(),
            batch_input: String::new(),
            game_input: String::new(),
            focus_item: false,
            previews: HashMap::new(),
            preview_requested: HashSet::new(),
            log: startup,
            tab: Tab::Single,
            notice: None,
            clipboard,
            last_clip,
            last_clip_poll: Instant::now(),
            logo,
            closing: None,
            show_log: true,
        }
    }

    fn auth(&self) -> Auth {
        Auth {
            anonymous: self.settings.anonymous,
            username: self.settings.username.clone(),
        }
    }

    fn selected_appid(&self) -> Option<u64> {
        games::resolve_input(&self.game_input).0
    }

    fn flash(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now()));
    }

    fn push_log(&mut self, text: &str) {
        for line in text.lines() {
            let line = line.trim_end();
            if line.is_empty() || is_progress_line(line) {
                continue;
            }
            self.log.push(line.to_string());
        }
        if self.log.len() > MAX_LOG_LINES {
            let excess = self.log.len() - MAX_LOG_LINES;
            self.log.drain(0..excess);
        }
    }

    fn save_settings(&mut self) {
        self.settings.save(&self.project);
        self.settings_dirty = false;
        self.settings_saved_at = Instant::now();
    }

    fn save_window_size(&mut self, ctx: &egui::Context) {
        if let Some(rect) = ctx.input(|input| input.viewport().inner_rect) {
            let width = rect.width().round();
            let height = rect.height().round();
            if width >= 800.0 {
                self.settings.window_width = width as u32;
            }
            if height >= 560.0 {
                self.settings.window_height = height as u32;
            }
        }
    }

    fn cancel_all(&mut self) {
        self.queue_run.stop.store(true, Ordering::SeqCst);
        self.single_run.stop.store(true, Ordering::SeqCst);
        self.login_cancel.store(true, Ordering::SeqCst);
        for item in &mut self.items {
            if is_active(&item.status) {
                item.cancel.store(true, Ordering::SeqCst);
                item.kill.store(true, Ordering::SeqCst);
            }
        }
        if let Some(item) = &mut self.single_item {
            if is_active(&item.status) {
                item.cancel.store(true, Ordering::SeqCst);
                item.kill.store(true, Ordering::SeqCst);
            }
        }
        if let Some(dialog) = self.login_dialog.take() {
            if let Some(reply) = dialog.reply {
                let _ = reply.send(BridgeReply::Login(None));
            }
        }
        if let Some(dialog) = self.guard_dialog.take() {
            let _ = dialog.reply.send(BridgeReply::Guard(None));
        }
    }

    fn any_modal_open(&self) -> bool {
        self.settings_open
            || self.game_picker_open
            || self.login_dialog.is_some()
            || self.guard_dialog.is_some()
    }

    fn has_visible_gif(&self) -> bool {
        match self.tab {
            Tab::Single => self
                .single_item
                .as_ref()
                .and_then(|item| self.previews.get(&item.fileid))
                .is_some_and(|preview| matches!(preview.as_ref(), PreviewData::Gif { .. })),
            Tab::Batch => self.items.iter().any(|item| {
                self.previews
                    .get(&item.fileid)
                    .is_some_and(|preview| matches!(preview.as_ref(), PreviewData::Gif { .. }))
            }),
        }
    }

    fn prune_previews(&mut self) {
        let mut live: HashSet<u64> = self.items.iter().map(|item| item.fileid).collect();
        if let Some(item) = &self.single_item {
            live.insert(item.fileid);
        }
        self.previews.retain(|fileid, _| live.contains(fileid));
    }

    fn copy_log_to_clipboard(&mut self) {
        if self.log.is_empty() {
            self.flash("Activity log is empty.");
            return;
        }
        let text = self.log.join("\n");
        if let Some(clipboard) = self.clipboard.as_mut() {
            if clipboard.set_text(text).is_ok() {
                self.flash("Activity log copied to clipboard.");
                return;
            }
        }
        self.flash("Could not access the clipboard.");
    }

    fn drain_events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                AppEvent::Log(text) => self.push_log(&text),
                AppEvent::Status {
                    id,
                    status,
                    detail,
                    progress,
                } => self.apply_status(id, status, detail, progress),
                AppEvent::Resolved(resolved) => self.handle_resolved(resolved),
                AppEvent::Titles(metas) => self.handle_titles(metas),
                AppEvent::Preview { fileid, decoded } => self.handle_preview(ctx, fileid, decoded),
                AppEvent::PreviewFailed { fileid } => {
                    self.preview_requested.remove(&fileid);
                    self.previews.insert(fileid, Arc::new(PreviewData::None));
                }
                AppEvent::LoginPrompt { suggested, reply } => {
                    self.login_dialog = Some(LoginPromptState {
                        username: if self.settings.username.trim().is_empty() {
                            suggested.clone()
                        } else {
                            self.settings.username.clone()
                        },
                        suggested,
                        password: String::new(),
                        error: None,
                        reply: Some(reply),
                        manual: false,
                    });
                    ctx.request_repaint();
                }
                AppEvent::GuardPrompt { reply } => {
                    self.guard_dialog = Some(GuardPromptState {
                        code: String::new(),
                        error: None,
                        reply,
                    });
                    ctx.request_repaint();
                }
                AppEvent::LoginDone(result) => {
                    self.login_running = false;
                    if result.ok {
                        self.settings.username = result.username.clone();
                        self.settings_dirty = true;
                        self.push_log(&format!(
                            "[auth] logged in as {} (token cached by SteamCMD)",
                            result.username
                        ));
                        self.flash(format!("Signed in as {}.", result.username));
                    } else {
                        self.push_log(&format!("[auth] login failed: {}", result.detail));
                        self.flash(format!("Login failed: {}", result.detail));
                    }
                }
                AppEvent::Finished { kind, result } => self.handle_finished(kind, result),
            }
        }
    }

    fn apply_status(&mut self, id: u64, status: String, detail: String, progress: Option<f32>) {
        let mut single_hit = false;
        if let Some(item) = self.single_item.as_mut() {
            if item.id == id {
                item.status = status.clone();
                item.detail = detail.clone();
                item.progress = progress;
                single_hit = true;
            }
        }
        if let Some(item) = self.items.iter_mut().find(|item| item.id == id) {
            item.status = status.clone();
            item.detail = detail.clone();
            item.progress = progress;
        }
        if single_hit {
            self.single_status = status.clone();
            self.single_progress = progress;
            self.single_message = if detail.trim().is_empty() {
                nice(&status)
            } else {
                format!("{}: {}", nice(&status), detail)
            };
        }
    }

    fn handle_resolved(&mut self, resolved: Resolved) {
        let selected = self.selected_appid();
        match resolved.purpose {
            ResolvePurpose::Single => {
                if !self.single_resolving || resolved.token != self.single_resolve_token {
                    return;
                }
                self.single_resolving = false;
                if resolved.is_collection {
                    let appid = resolved.appid.or(selected);
                    let children = resolved.children.clone();
                    self.expand_collection(appid, children);
                    self.single_status = "idle".to_string();
                    self.single_progress = None;
                    self.single_message =
                        format!("Collection {} added to the Batch tab.", resolved.fileid);
                    self.tab = Tab::Batch;
                    return;
                }

                if let Some(error) = &resolved.resolve_error {
                    self.push_log(&format!(
                        "[item] {}: could not verify details ({error})",
                        resolved.fileid
                    ));
                }
                if let Some(message) = &resolved.detail_error {
                    self.push_log(&format!(
                        "[item] {}: {message}; attempting download anyway",
                        resolved.fileid
                    ));
                }

                let Some(appid) = resolved.appid.or(selected) else {
                    self.single_status = "failed".to_string();
                    self.single_progress = Some(0.0);
                    self.single_message = format!(
                        "Could not detect the App ID for item {}. Pick the game above or paste a full Workshop URL.",
                        resolved.fileid
                    );
                    self.flash(format!(
                        "Could not detect the App ID for item {}.",
                        resolved.fileid
                    ));
                    self.push_log(&format!(
                        "[item] App ID detection failed for {}",
                        resolved.fileid
                    ));
                    return;
                };

                let title = resolved
                    .title
                    .filter(|title| !title.trim().is_empty())
                    .unwrap_or_else(|| format!("Item {}", resolved.fileid));
                let item = self.make_item(
                    appid,
                    resolved.fileid,
                    title,
                    resolved.description,
                    resolved.preview_url,
                );
                let fileid = item.fileid;
                let preview_url = item.preview_url.clone();
                self.single_item = Some(item);
                self.prune_previews();
                self.request_preview(fileid, &preview_url);
                self.single_status = "queued".to_string();
                self.single_progress = None;
                self.single_message = "Item resolved. Starting download...".to_string();
                self.start_single_download();
            }
            ResolvePurpose::Queue => {
                if resolved.is_collection {
                    let appid = resolved.appid.or(selected);
                    self.expand_collection(appid, resolved.children);
                    return;
                }
                if let Some(message) = resolved.detail_error {
                    self.push_log(&format!(
                        "[queue] item {} skipped: {message}",
                        resolved.fileid
                    ));
                    self.flash(format!("Item {} skipped: {message}", resolved.fileid));
                    return;
                }
                let Some(appid) = resolved.appid.or(selected) else {
                    self.push_log(&format!(
                        "[queue] item {}: could not detect the App ID",
                        resolved.fileid
                    ));
                    self.flash(format!(
                        "Could not detect the App ID for item {}.",
                        resolved.fileid
                    ));
                    return;
                };
                if let Some(error) = &resolved.resolve_error {
                    self.push_log(&format!(
                        "[queue] {}: could not verify ({error}); adding anyway",
                        resolved.fileid
                    ));
                }
                let title = resolved
                    .title
                    .filter(|title| !title.trim().is_empty())
                    .unwrap_or_else(|| format!("Item {}", resolved.fileid));
                self.enqueue(
                    appid,
                    resolved.fileid,
                    title,
                    resolved.description,
                    resolved.preview_url,
                );
            }
        }
    }

    fn handle_titles(&mut self, metas: Vec<ItemMeta>) {
        let mut previews = Vec::new();
        for meta in metas {
            for item in self
                .items
                .iter_mut()
                .filter(|item| item.fileid == meta.fileid)
            {
                if let Some(title) = &meta.title {
                    if !title.trim().is_empty() {
                        item.title = title.clone();
                    }
                }
                if let Some(appid) = meta.appid {
                    if appid > 0 {
                        item.appid = appid;
                    }
                }
                if !meta.description.is_empty() {
                    item.description = meta.description.clone();
                }
                if !meta.preview_url.is_empty() {
                    item.preview_url = meta.preview_url.clone();
                }
            }
            if let Some(item) = self.single_item.as_mut() {
                if item.fileid == meta.fileid {
                    if let Some(title) = &meta.title {
                        if !title.trim().is_empty() {
                            item.title = title.clone();
                        }
                    }
                    if !meta.description.is_empty() {
                        item.description = meta.description.clone();
                    }
                    if !meta.preview_url.is_empty() {
                        item.preview_url = meta.preview_url.clone();
                    }
                }
            }
            if !meta.preview_url.is_empty() {
                previews.push((meta.fileid, meta.preview_url));
            }
        }
        for (fileid, url) in previews {
            self.request_preview(fileid, &url);
        }
    }

    fn handle_preview(&mut self, ctx: &egui::Context, fileid: u64, decoded: DecodedPreview) {
        self.preview_requested.remove(&fileid);
        let still_needed = self.items.iter().any(|item| item.fileid == fileid)
            || self
                .single_item
                .as_ref()
                .is_some_and(|item| item.fileid == fileid);
        if !still_needed {
            return;
        }
        let data = match decoded {
            DecodedPreview::Image(image) => PreviewData::Image(ctx.load_texture(
                format!("preview-{fileid}"),
                image,
                TextureOptions::LINEAR,
            )),
            DecodedPreview::Gif { frames, delays } => {
                let textures = frames
                    .into_iter()
                    .enumerate()
                    .map(|(index, image)| {
                        ctx.load_texture(
                            format!("preview-{fileid}-{index}"),
                            image,
                            TextureOptions::LINEAR,
                        )
                    })
                    .collect();
                PreviewData::Gif {
                    frames: textures,
                    delays,
                    started: Instant::now(),
                }
            }
        };
        self.previews.insert(fileid, Arc::new(data));
        ctx.request_repaint();
    }

    fn request_preview(&mut self, fileid: u64, url: &str) {
        if fileid == 0 || url.trim().is_empty() {
            return;
        }
        if self.previews.contains_key(&fileid) || !self.preview_requested.insert(fileid) {
            return;
        }
        if self
            .preview_tx
            .send(PreviewJob {
                fileid,
                url: url.to_string(),
            })
            .is_err()
        {
            self.preview_requested.remove(&fileid);
        }
    }

    fn queue_resolve(&self, purpose: ResolvePurpose, token: u64, fileid: u64, appid: Option<u64>) {
        let _ = self.resolve_tx.send(ResolveJob::Item {
            purpose,
            token,
            fileid,
            appid,
        });
    }

    fn request_titles(&self, appid: Option<u64>, fileids: Vec<u64>) {
        if fileids.is_empty() {
            return;
        }
        let _ = self.resolve_tx.send(ResolveJob::Titles { appid, fileids });
    }

    fn make_item(
        &mut self,
        appid: u64,
        fileid: u64,
        title: String,
        description: String,
        preview_url: String,
    ) -> QueueItem {
        self.next_id += 1;
        QueueItem {
            id: self.next_id,
            appid,
            fileid,
            title,
            description,
            preview_url,
            status: "queued".to_string(),
            detail: String::new(),
            progress: None,
            cancel: Arc::new(AtomicBool::new(false)),
            kill: Arc::new(AtomicBool::new(false)),
        }
    }

    fn enqueue(
        &mut self,
        appid: u64,
        fileid: u64,
        title: String,
        description: String,
        preview_url: String,
    ) -> bool {
        if self
            .items
            .iter()
            .any(|item| item.fileid == fileid && item.appid == appid)
        {
            self.push_log(&format!("[queue] already queued {appid}:{fileid}"));
            return false;
        }
        let item = self.make_item(appid, fileid, title, description, preview_url);
        self.request_preview(item.fileid, &item.preview_url);
        self.push_log(&format!("[queue] added {fileid} (App {appid})"));
        self.items.push(item);
        true
    }

    fn expand_collection(&mut self, appid: Option<u64>, children: Vec<u64>) {
        if children.is_empty() {
            self.push_log("[queue] collection is empty");
            self.flash("That collection is empty.");
            return;
        }
        self.push_log(&format!(
            "[queue] collection expands to {} item(s)",
            children.len()
        ));
        if let Some(appid) = appid {
            let mut added = 0usize;
            for &child in &children {
                if self.enqueue(
                    appid,
                    child,
                    format!("Item {child}"),
                    String::new(),
                    String::new(),
                ) {
                    added += 1;
                }
            }
            self.request_titles(Some(appid), children);
            if added == 0 {
                self.flash("All items in that collection are already queued.");
            } else {
                self.flash(format!("Added {added} collection item(s) to Batch."));
            }
        } else {
            for child in children {
                self.queue_resolve(ResolvePurpose::Queue, 0, child, None);
            }
            self.flash("Looking up collection items...");
        }
        self.tab = Tab::Batch;
    }

    fn parse_jobs(&self, text: &str) -> Vec<(u64, Option<u64>)> {
        let selected = self.selected_appid();
        let mut seen = HashSet::new();
        let mut jobs = Vec::new();
        for token in text.split(|character: char| {
            character.is_whitespace() || character == ',' || character == ';'
        }) {
            let token = token.trim();
            if token.is_empty() {
                continue;
            }
            let Some(fileid) = workshop_api::extract_workshop_id(token) else {
                continue;
            };
            if !seen.insert(fileid) {
                continue;
            }
            jobs.push((fileid, appid_from_url(token).or(selected)));
        }
        jobs
    }

    fn begin_single(&mut self) {
        if self.single_run.running || self.queue_run.running {
            self.flash("A download is already running. Wait or stop it first.");
            return;
        }
        if self.login_running {
            self.flash("A Steam login is in progress. Try again in a moment.");
            return;
        }
        let jobs = self.parse_jobs(&self.item_input);
        if jobs.is_empty() {
            self.flash("Paste a Workshop item URL or file ID first.");
            return;
        }
        if jobs.len() > 1 {
            let count = jobs.len();
            for (fileid, appid) in jobs {
                self.queue_resolve(ResolvePurpose::Queue, 0, fileid, appid);
            }
            self.item_input.clear();
            self.tab = Tab::Batch;
            self.single_status = "idle".to_string();
            self.single_message = format!("{count} items added to the Batch tab.");
            self.flash(format!("{count} items added to the Batch queue."));
            self.push_log(&format!("[item] {count} IDs found, adding to Batch"));
            return;
        }

        let (fileid, appid) = jobs[0];
        self.single_resolve_token = self.single_resolve_token.wrapping_add(1);
        let token = self.single_resolve_token;
        self.single_item = None;
        self.prune_previews();
        self.single_resolving = true;
        self.single_status = "resolving".to_string();
        self.single_progress = None;
        self.single_message = format!("Resolving item {fileid}...");
        self.push_log(&format!("[item] resolving {fileid}..."));
        self.queue_resolve(ResolvePurpose::Single, token, fileid, appid);
    }

    fn add_text_to_queue(&mut self, text: &str) -> bool {
        let jobs = self.parse_jobs(text);
        if jobs.is_empty() {
            self.flash("Enter Workshop URLs or file IDs first.");
            return false;
        }
        let count = jobs.len();
        for (fileid, appid) in jobs {
            self.queue_resolve(ResolvePurpose::Queue, 0, fileid, appid);
        }
        self.tab = Tab::Batch;
        self.push_log(&format!("[queue] resolving {count} item(s)..."));
        self.flash(format!("{count} item(s) queued for lookup."));
        true
    }

    fn add_single_input_to_queue(&mut self) {
        let text = self.item_input.clone();
        if self.add_text_to_queue(&text) {
            self.item_input.clear();
        }
    }

    fn add_batch_input_to_queue(&mut self) {
        let text = if self.batch_input.trim().is_empty() {
            self.item_input.clone()
        } else {
            self.batch_input.clone()
        };
        if self.add_text_to_queue(&text) {
            if !self.batch_input.trim().is_empty() {
                self.batch_input.clear();
            } else {
                self.item_input.clear();
            }
        }
    }

    fn start_single_download(&mut self) {
        if self.single_run.running {
            return;
        }
        if self.queue_run.running {
            self.flash("A batch download is running. Finish or stop it first.");
            return;
        }
        let Some(item) = self.single_item.as_ref() else {
            return;
        };
        let output = util::expand_path(&self.settings.output_dir);
        if output.as_os_str().is_empty() {
            self.flash("Choose an output directory first.");
            return;
        }
        if let Err(error) = fs::create_dir_all(&output) {
            self.flash(format!("Could not create the output folder: {error}"));
            return;
        }

        let download = item.download();
        let title = item.title.clone();
        let output_text = output.display().to_string();
        self.single_progress = None;
        self.single_status = "downloading".to_string();
        self.single_message = format!("Starting {title}...");
        self.single_run = ActiveRun {
            running: true,
            stop: Arc::new(AtomicBool::new(false)),
        };
        self.push_log(&format!(
            "[item] starting single download (provider: {})",
            provider_label(&self.settings.provider)
        ));
        self.push_log(&format!("[item] output: {output_text}"));
        let stop = self.single_run.stop.clone();
        self.spawn_download(RunKind::Single, vec![download], stop, output);
    }

    fn start_queue(&mut self) {
        if self.queue_run.running || self.single_run.running || self.login_running {
            return;
        }
        if self.items.is_empty() {
            self.flash("Batch queue is empty. Add items first.");
            return;
        }
        let output = util::expand_path(&self.settings.output_dir);
        if output.as_os_str().is_empty() {
            self.flash("Choose an output directory.");
            return;
        }
        if let Err(error) = fs::create_dir_all(&output) {
            self.flash(format!("Could not create the output folder: {error}"));
            return;
        }

        let mut downloads = Vec::new();
        for item in &mut self.items {
            if item.status == "done" || item.cancel.load(Ordering::SeqCst) {
                continue;
            }
            if item.appid == 0 {
                continue;
            }
            item.status = "queued".to_string();
            item.detail.clear();
            item.progress = None;
            downloads.push(item.download());
        }
        if downloads.is_empty() {
            self.flash("Nothing to download. Clear finished rows or add new items.");
            return;
        }
        self.queue_run = ActiveRun {
            running: true,
            stop: Arc::new(AtomicBool::new(false)),
        };
        self.push_log(&format!(
            "[queue] starting batch download: {} item(s) (provider: {})",
            downloads.len(),
            provider_label(&self.settings.provider)
        ));
        let stop = self.queue_run.stop.clone();
        self.spawn_download(RunKind::Batch, downloads, stop, output);
    }

    fn stop_single(&mut self) {
        if !self.single_run.running && !self.single_resolving {
            return;
        }
        self.single_resolve_token = self.single_resolve_token.wrapping_add(1);
        self.single_run.stop.store(true, Ordering::SeqCst);
        if let Some(item) = &mut self.single_item {
            item.cancel.store(true, Ordering::SeqCst);
            item.kill.store(true, Ordering::SeqCst);
        }
        self.single_resolving = false;
        self.single_status = "cancelled".to_string();
        self.single_message = "Stop requested.".to_string();
        self.push_log("[item] stop requested");
    }

    fn stop_queue(&mut self) {
        if !self.queue_run.running {
            return;
        }
        self.queue_run.stop.store(true, Ordering::SeqCst);
        for item in &mut self.items {
            if matches!(item.status.as_str(), "downloading" | "verifying") {
                item.cancel.store(true, Ordering::SeqCst);
                item.kill.store(true, Ordering::SeqCst);
            }
        }
        self.push_log("[queue] stop requested");
    }

    fn spawn_download(
        &mut self,
        kind: RunKind,
        items: Vec<DownloadItem>,
        stop: Arc<AtomicBool>,
        output: PathBuf,
    ) {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        let project = self.project.clone();
        let provider = self.settings.provider.clone();
        let auth = self.auth();
        let spawned = thread::Builder::new()
            .name("download".to_string())
            .spawn(move || {
                let events = Arc::new(ChannelEvents {
                    tx: tx.clone(),
                    ctx: ctx.clone(),
                }) as Arc<dyn Events>;
                let bridge = Arc::new(UiBridge {
                    tx: tx.clone(),
                    ctx: ctx.clone(),
                }) as Arc<dyn Bridge>;
                let result = if provider == "ggntw" {
                    GgNetworkManager::new(events).run_queue(&items, &output, &stop)
                } else {
                    SteamCmdManager::new(util::steamcmd_dir(&project), events, bridge)
                        .run_queue(&items, &auth, &output, &stop)
                };
                let _ = tx.send(AppEvent::Finished { kind, result });
                ctx.request_repaint();
            });
        if spawned.is_err() {
            self.queue_run.running = false;
            self.single_run.running = false;
            self.flash("Could not start the download worker.");
        }
    }

    fn handle_finished(&mut self, kind: RunKind, result: RunResult) {
        match kind {
            RunKind::Single => self.finish_single(result),
            RunKind::Batch => self.finish_batch(result),
        }
    }

    fn finish_single(&mut self, result: RunResult) {
        self.single_run.running = false;
        let was_cancelled = self.single_run.stop.load(Ordering::SeqCst)
            || result.detail.to_lowercase().contains("cancel");

        let mut saved_path = None;
        if let Some(item) = &self.single_item {
            if item.status != "done" && !was_cancelled {
                saved_path = staged_item_on_disk(&self.project, item.appid, item.fileid);
                if let Some(path) = &saved_path {
                    if let Some(item) = self.single_item.as_mut() {
                        item.status = "done".to_string();
                        item.detail = format!("Saved at {}", path.display());
                        item.progress = Some(1.0);
                    }
                }
            }
        }

        let (mut status, mut detail) = match self.single_item.as_ref() {
            Some(item) => (item.status.clone(), item.detail.clone()),
            None => ("failed".to_string(), "No item was loaded".to_string()),
        };

        if !result.ok {
            if detail.trim().is_empty() {
                detail = result.detail.clone();
            }
            if was_cancelled {
                status = "cancelled".to_string();
            } else {
                status = "failed".to_string();
            }
            if let Some(item) = self.single_item.as_mut() {
                item.status = status.clone();
                item.detail = detail.clone();
            }
            self.push_log(&format!("[item] download stopped: {}", result.detail));
            if !was_cancelled {
                self.flash(format!("Download failed: {}", result.detail));
            }
        }
        if let Some(path) = saved_path {
            self.push_log(&format!("[done] item found on disk at {}", path.display()));
        }

        match status.as_str() {
            "done" => {
                self.single_status = "done".to_string();
                self.single_progress = Some(1.0);
                self.single_message = if detail.trim().is_empty() {
                    "Done.".to_string()
                } else {
                    format!("Done: {detail}")
                };
                self.push_log(&format!(
                    "[done] item saved to {}",
                    util::expand_path(&self.settings.output_dir).display()
                ));
                self.play_finish();
                self.maybe_open_output();
            }
            "cancelled" => {
                self.single_status = "cancelled".to_string();
                self.single_progress = Some(0.0);
                self.single_message = if detail.trim().is_empty() {
                    "Cancelled.".to_string()
                } else {
                    format!("Cancelled: {detail}")
                };
            }
            _ => {
                self.single_status = "failed".to_string();
                self.single_progress = Some(0.0);
                self.single_message = if detail.trim().is_empty() {
                    "Download failed.".to_string()
                } else {
                    format!("Failed: {detail}")
                };
                if result.ok {
                    self.flash("Download failed.");
                }
            }
        }
    }

    fn finish_batch(&mut self, result: RunResult) {
        self.queue_run.running = false;
        let was_cancelled = self.queue_run.stop.load(Ordering::SeqCst)
            || result.detail.to_lowercase().contains("cancel");

        let mut found = Vec::new();
        for entry in &result.results {
            if entry.status != "failed" {
                continue;
            }
            let Some(index) = self.items.iter().position(|item| item.id == entry.id) else {
                continue;
            };
            let (appid, fileid, title) = {
                let item = &self.items[index];
                (item.appid, item.fileid, item.title.clone())
            };
            if let Some(path) = staged_item_on_disk(&self.project, appid, fileid) {
                self.items[index].status = "done".to_string();
                self.items[index].detail = format!("Saved at {}", path.display());
                self.items[index].progress = Some(1.0);
                found.push(format!(
                    "[done] {title} found on disk at {}",
                    path.display()
                ));
            }
        }
        for line in found {
            self.push_log(&line);
        }

        if !result.ok && result.results.is_empty() {
            let new_status = if was_cancelled { "cancelled" } else { "failed" };
            for item in &mut self.items {
                if item.status == "queued" {
                    item.status = new_status.to_string();
                    item.detail = result.detail.clone();
                }
            }
        }

        let mut done = 0usize;
        let mut failed = 0usize;
        let mut cancelled = 0usize;
        for entry in &result.results {
            let status = self
                .items
                .iter()
                .find(|item| item.id == entry.id)
                .map(|item| item.status.clone())
                .unwrap_or_else(|| entry.status.clone());
            match status.as_str() {
                "done" => done += 1,
                "cancelled" => cancelled += 1,
                _ => {
                    failed += 1;
                    if !entry.detail.trim().is_empty() {
                        self.push_log(&format!("[failed] {}: {}", entry.fileid, entry.detail));
                    }
                }
            }
        }

        if !result.ok {
            self.push_log(&format!("[queue] stopped: {}", result.detail));
            self.flash(format!("Download stopped: {}", result.detail));
        }
        if done > 0 {
            self.push_log(&format!("[done] {done} item(s) finished, {failed} failed"));
            self.play_finish();
            self.maybe_open_output();
        } else if failed > 0 {
            self.push_log(&format!("[done] all items failed ({failed})"));
        } else if cancelled > 0 || was_cancelled {
            self.push_log("[done] queue stopped");
        } else if result.ok {
            self.push_log("[done] queue finished (nothing downloaded)");
        }
    }

    fn play_finish(&mut self) {
        util::play_finish_sound(&self.project);
        self.push_log("[sounds] finish sound");
    }

    fn maybe_open_output(&mut self) {
        if self.settings.auto_open {
            self.open_output();
        } else {
            self.push_log("[open] download finished, auto-open is disabled");
        }
    }

    fn open_output(&mut self) {
        let path = util::expand_path(&self.settings.output_dir);
        if path.as_os_str().is_empty() {
            self.flash("No output folder is set.");
            return;
        }
        if let Err(error) = fs::create_dir_all(&path) {
            self.flash(format!("Could not open the output folder: {error}"));
            return;
        }
        util::open_path(&path);
    }

    fn pick_output(&mut self) {
        let mut dialog = rfd::FileDialog::new().set_title("Choose download folder");
        let current = util::expand_path(&self.settings.output_dir);
        if current.is_dir() {
            dialog = dialog.set_directory(&current);
        }
        if let Some(path) = dialog.pick_folder() {
            self.settings.output_dir = path.to_string_lossy().into_owned();
            self.settings_dirty = true;
        }
    }

    fn import_list(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Text files", &["txt"])
            .pick_file()
        else {
            return;
        };
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) => {
                self.flash(format!("Import failed: {error}"));
                return;
            }
        };
        let selected = self.selected_appid();
        let mut count = 0usize;
        let mut errors = 0usize;
        for (line_number, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with("URL:") {
                continue;
            }
            if let Some((appid, fileid)) = parse_appid_fileid(line) {
                self.queue_resolve(ResolvePurpose::Queue, 0, fileid, Some(appid));
                count += 1;
                continue;
            }
            if let Some(fileid) = workshop_api::extract_workshop_id(line) {
                let appid = appid_from_url(line).or(selected);
                self.queue_resolve(ResolvePurpose::Queue, 0, fileid, appid);
                count += 1;
                continue;
            }
            errors += 1;
            if errors <= 20 {
                self.push_log(&format!(
                    "[import] line {}: {}",
                    line_number + 1,
                    line.chars().take(70).collect::<String>()
                ));
            }
        }
        self.tab = Tab::Batch;
        self.push_log(&format!(
            "[import] loaded {count} item line(s); {errors} skipped"
        ));
        self.flash(format!("Imported {count} item(s); {errors} skipped."));
    }

    fn export_queue(&mut self) {
        if self.items.is_empty() {
            self.flash("The queue is empty.");
            return;
        }
        let Some(path) = rfd::FileDialog::new()
            .set_file_name("workshop_queue.txt")
            .add_filter("Text files", &["txt"])
            .save_file()
        else {
            return;
        };
        let mut text = String::new();
        for item in &self.items {
            text.push_str(&format!(
                "URL: https://steamcommunity.com/sharedfiles/filedetails/?id={}\n{}:{}\n",
                item.fileid, item.appid, item.fileid
            ));
        }
        match fs::write(&path, text) {
            Ok(()) => {
                self.push_log(&format!(
                    "[export] wrote {} item(s) to {}",
                    self.items.len(),
                    path.display()
                ));
                self.flash(format!("Queue exported to {}.", path.display()));
            }
            Err(error) => self.flash(format!("Export failed: {error}")),
        }
    }

    fn open_settings(&mut self) {
        self.settings_draft = AccountDraft::from_settings(&self.settings);
        self.settings_open = true;
    }

    fn apply_draft(&mut self) {
        let draft = std::mem::replace(
            &mut self.settings_draft,
            AccountDraft::from_settings(&self.settings),
        );
        self.settings.username = draft.username.trim().to_string();
        self.settings.output_dir = draft.output_dir.trim().to_string();
        if self.settings.output_dir.is_empty() {
            self.settings.output_dir = util::default_output_dir(&self.project)
                .to_string_lossy()
                .into_owned();
        }
        self.settings.anonymous = draft.anonymous;
        self.settings.auto_open = draft.auto_open;
        self.settings.provider = if draft.provider == "ggntw" {
            "ggntw".to_string()
        } else {
            "steamcmd".to_string()
        };
        self.settings_dirty = false;
        self.settings.save(&self.project);
        self.settings_saved_at = Instant::now();
    }

    fn open_manual_login(&mut self) {
        if self.settings.anonymous {
            self.flash("Uncheck Anonymous mode to sign in.");
            return;
        }
        if self.login_running || self.queue_run.running || self.single_run.running {
            self.flash("Wait for the current download or login to finish.");
            return;
        }
        self.login_dialog = Some(LoginPromptState {
            suggested: self.settings.username.clone(),
            username: self.settings.username.clone(),
            password: String::new(),
            error: None,
            reply: None,
            manual: true,
        });
    }

    fn start_login(&mut self, username: &str, password: &str) {
        let username = username.trim().to_string();
        if username.is_empty() {
            self.flash("Enter a Steam username.");
            return;
        }
        if self.login_running {
            self.flash("A login is already running.");
            return;
        }
        if self.queue_run.running || self.single_run.running {
            self.flash("Stop the current download before signing in.");
            return;
        }
        self.login_running = true;
        self.login_cancel = Arc::new(AtomicBool::new(false));
        self.push_log(&format!("[auth] starting login as {username}..."));

        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        let steamcmd = util::steamcmd_dir(&self.project);
        let password = password.to_string();
        let cancel = self.login_cancel.clone();
        let spawned = thread::Builder::new()
            .name("login".to_string())
            .spawn(move || {
                let events = Arc::new(ChannelEvents {
                    tx: tx.clone(),
                    ctx: ctx.clone(),
                }) as Arc<dyn Events>;
                let bridge = Arc::new(UiBridge {
                    tx: tx.clone(),
                    ctx: ctx.clone(),
                }) as Arc<dyn Bridge>;
                let manager = SteamCmdManager::new(steamcmd, events, bridge);
                let result = manager.login(&username, &password, &cancel);
                let _ = tx.send(AppEvent::LoginDone(result));
                ctx.request_repaint();
            });
        if spawned.is_err() {
            self.login_running = false;
            self.flash("Could not start the login worker.");
        }
    }

    fn apply_row_action(&mut self, action: RowAction) {
        match action {
            RowAction::Cancel(id) => {
                if let Some(item) = self.items.iter_mut().find(|item| item.id == id) {
                    item.cancel.store(true, Ordering::SeqCst);
                    item.kill.store(true, Ordering::SeqCst);
                    if item.status == "queued" {
                        item.status = "cancelled".to_string();
                        item.detail = "Cancelled".to_string();
                    } else if is_active(&item.status) {
                        item.detail = "Cancelling current download...".to_string();
                    }
                }
            }
            RowAction::Remove(id) => {
                if let Some(index) = self.items.iter().position(|item| item.id == id) {
                    let item = self.items.remove(index);
                    item.cancel.store(true, Ordering::SeqCst);
                    item.kill.store(true, Ordering::SeqCst);
                    self.push_log(&format!("[queue] removed {}", item.fileid));
                    self.prune_previews();
                }
            }
            RowAction::MoveUp(id) => {
                if let Some(index) = self.items.iter().position(|item| item.id == id) {
                    if index > 0 {
                        self.items.swap(index, index - 1);
                    }
                }
            }
            RowAction::MoveDown(id) => {
                if let Some(index) = self.items.iter().position(|item| item.id == id) {
                    if index + 1 < self.items.len() {
                        self.items.swap(index, index + 1);
                    }
                }
            }
        }
    }

    fn clear_finished(&mut self) {
        let before = self.items.len();
        self.items
            .retain(|item| !matches!(item.status.as_str(), "done" | "failed" | "cancelled"));
        let removed = before - self.items.len();
        if removed > 0 {
            self.push_log(&format!("[queue] removed {removed} finished row(s)"));
            self.prune_previews();
        }
    }

    fn summary(&self) -> String {
        if self.items.is_empty() {
            return "Queue is empty".to_string();
        }
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for item in &self.items {
            *counts.entry(item.status.as_str()).or_default() += 1;
        }
        let mut parts = vec![format!(
            "{} {}",
            self.items.len(),
            if self.items.len() == 1 {
                "item"
            } else {
                "items"
            }
        )];
        for status in [
            "queued",
            "downloading",
            "verifying",
            "done",
            "failed",
            "cancelled",
        ] {
            if let Some(count) = counts.get(status) {
                parts.push(format!("{count} {}", nice(status)));
            }
        }
        parts.join("  ·  ")
    }

    fn poll_clipboard(&mut self, ctx: &egui::Context) {
        if self.any_modal_open() || !ctx.input(|input| input.focused) {
            return;
        }
        if self.last_clip_poll.elapsed() < Duration::from_millis(600) {
            return;
        }
        self.last_clip_poll = Instant::now();
        let Some(clipboard) = self.clipboard.as_mut() else {
            return;
        };
        let Ok(text) = clipboard.get_text() else {
            return;
        };
        let text = text.trim().to_string();
        if text.is_empty() || text == self.last_clip {
            return;
        }
        self.last_clip = text.clone();
        if let Some(fileid) = workshop_api::extract_workshop_url_id(&text) {
            match self.tab {
                Tab::Single => {
                    if workshop_api::extract_workshop_id(&self.item_input) != Some(fileid) {
                        self.item_input = text;
                        self.focus_item = true;
                        ctx.request_repaint();
                    }
                }
                Tab::Batch => {
                    if self.batch_input.trim() != text {
                        self.batch_input = text;
                        ctx.request_repaint();
                    }
                }
            }
            return;
        }
        if let Some(appid) = workshop_api::extract_app_url_id(&text) {
            if appid > 0 && self.game_input.trim() != text {
                self.game_input = text;
                ctx.request_repaint();
            }
        }
    }

    fn draw_header(&mut self, ctx: &egui::Context) {
        let (auth_text, auth_dot, auth_color) = self.auth_badge();
        let can_login = !self.settings.anonymous && !self.login_running;
        let mut open_settings = false;
        let mut open_login = false;
        let mut open_workshop = false;

        egui::TopBottomPanel::top("header")
            .show_separator_line(true)
            .frame(
                Frame::NONE
                    .fill(HEADER_BG)
                    .inner_margin(Margin::symmetric(16, 10)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if let Some(logo) = &self.logo {
                        ui.add(
                            egui::Image::new(logo)
                                .fit_to_exact_size(Vec2::splat(34.0))
                                .corner_radius(4.0),
                        );
                        ui.add_space(4.0);
                    }
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(RichText::new("WorkshopDL").size(19.0).strong().color(TEXT));
                        ui.label(
                            RichText::new("Steam Workshop downloader")
                                .size(10.5)
                                .color(MUTED),
                        );
                    });
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        ui.add_space(5.0);
                        draw_status_pill(ui, &auth_text, auth_dot, auth_color);
                    });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Steam Workshop").clicked() {
                            open_workshop = true;
                        }
                        if ui.button("Account").clicked() {
                            open_settings = true;
                        }
                        if ui
                            .add_enabled(can_login, Button::new("Login"))
                            .on_hover_text(if self.settings.anonymous {
                                "Uncheck Anonymous mode to sign in with a Steam account."
                            } else {
                                "Sign in to Steam. Steam Guard is handled inside the app."
                            })
                            .clicked()
                        {
                            open_login = true;
                        }
                    });
                });
            });

        egui::TopBottomPanel::top("toolbar")
            .show_separator_line(true)
            .frame(
                Frame::NONE
                    .fill(TOOLBAR_BG)
                    .inner_margin(Margin::symmetric(16, 8)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .checkbox(&mut self.settings.anonymous, "Anonymous mode")
                        .on_hover_text(
                            "Download public items without an account. Uncheck to use your Steam account.",
                        )
                        .changed()
                    {
                        self.settings_dirty = true;
                        self.push_log(if self.settings.anonymous {
                            "[auth] anonymous mode enabled"
                        } else {
                            "[auth] account mode enabled"
                        });
                    }
                    ui.add_space(4.0);
                    ui.separator();
                    ui.add_space(4.0);
                    ui.label(RichText::new("Provider").size(11.0).color(MUTED));
                    let mut provider = self.settings.provider.clone();
                    ComboBox::from_id_salt("provider")
                        .selected_text(provider_label(&provider))
                        .width(124.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut provider,
                                "steamcmd".to_string(),
                                "SteamCMD",
                            );
                            ui.selectable_value(
                                &mut provider,
                                "ggntw".to_string(),
                                "GGNetwork",
                            );
                        });
                    if provider != self.settings.provider {
                        self.settings.provider = provider;
                        self.settings_dirty = true;
                        self.push_log(&format!(
                            "[provider] download provider set to {}",
                            provider_label(&self.settings.provider)
                        ));
                    }
                    ui.add_space(4.0);
                    ui.separator();
                    ui.add_space(4.0);
                    if ui
                        .checkbox(&mut self.settings.auto_open, "Auto-open folder")
                        .on_hover_text(
                            "Open the output folder in the file manager when a download finishes.",
                        )
                        .changed()
                    {
                        self.settings_dirty = true;
                        self.push_log(if self.settings.auto_open {
                            "[open] auto-open enabled"
                        } else {
                            "[open] auto-open disabled"
                        });
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{} supported games", games::all().len()))
                                .size(10.5)
                                .color(DIM),
                        );
                    });
                });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(48.0, 26.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.label(RichText::new("Save to").size(11.0).color(MUTED));
                        },
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Open").clicked() {
                            self.open_output();
                        }
                        if ui.button("Browse").clicked() {
                            self.pick_output();
                        }
                        let response = ui.add(
                            TextEdit::singleline(&mut self.settings.output_dir)
                                .margin(Margin::symmetric(8, 5))
                                .desired_width(ui.available_width().max(120.0))
                                .hint_text("Download folder"),
                        );
                        if response.changed() {
                            self.settings_dirty = true;
                        }
                    });
                });
            });

        if open_settings {
            self.open_settings();
        }
        if open_login {
            self.open_manual_login();
        }
        if open_workshop {
            desktop::open_workshop();
            self.push_log("[browse] opened the Steam Workshop in the browser");
        }
    }

    fn auth_badge(&self) -> (String, Color32, Color32) {
        if self.settings.anonymous {
            return ("Anonymous".to_string(), DIM, MUTED);
        }
        if self.login_running {
            return ("Signing in...".to_string(), BLUE, BLUE);
        }
        if self.settings.username.trim().is_empty() {
            return ("No username set".to_string(), YELLOW, YELLOW);
        }
        (format!("Steam: {}", self.settings.username), GREEN, TEXT)
    }

    fn draw_status_bar(&mut self, ctx: &egui::Context) {
        let notice = self
            .notice
            .as_ref()
            .filter(|(_, at)| at.elapsed() < Duration::from_secs(6))
            .map(|(text, _)| text.clone());
        let activity = if self.queue_run.running {
            Some("Batch download running...")
        } else if self.single_run.running {
            Some("Downloading item...")
        } else if self.single_resolving {
            Some("Resolving item...")
        } else if self.login_running {
            Some("Signing in to Steam...")
        } else {
            None
        };

        egui::TopBottomPanel::bottom("status")
            .show_separator_line(true)
            .frame(
                Frame::NONE
                    .fill(HEADER_BG)
                    .inner_margin(Margin::symmetric(14, 5)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if let Some(text) = &notice {
                        ui.label(RichText::new(text).size(11.0).color(TEXT));
                    } else if let Some(text) = activity {
                        ui.spinner();
                        ui.label(RichText::new(text).size(11.0).color(BLUE));
                    } else {
                        ui.label(RichText::new("Ready").size(11.0).color(DIM));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let log_label = if self.show_log {
                            "Hide Log"
                        } else {
                            "Show Log"
                        };
                        if subtle_button(ui, log_label, self.show_log) {
                            self.show_log = !self.show_log;
                        }
                        ui.separator();
                        ui.label(
                            RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                                .size(10.5)
                                .color(DIM),
                        );
                    });
                });
            });
    }

    fn draw_log_panel(&mut self, ctx: &egui::Context) {
        if !self.show_log {
            return;
        }
        let mut copy_log = false;
        let mut clear_log = false;

        egui::TopBottomPanel::bottom("log")
            .resizable(true)
            .show_separator_line(true)
            .default_height(148.0)
            .height_range(80.0..=340.0)
            .frame(
                Frame::NONE
                    .fill(CARD_BG)
                    .inner_margin(Margin::symmetric(14, 6)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Activity").size(11.5).strong().color(TEXT));
                    ui.label(
                        RichText::new(format!("({})", self.log.len()))
                            .size(10.5)
                            .color(DIM),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if subtle_button(ui, "Clear", false) {
                            clear_log = true;
                        }
                        if subtle_button(ui, "Copy", false) {
                            copy_log = true;
                        }
                    });
                });
                ui.add_space(4.0);
                ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let start = self.log.len().saturating_sub(800);
                        for line in &self.log[start..] {
                            ui.add(
                                Label::new(
                                    RichText::new(line)
                                        .monospace()
                                        .size(10.5)
                                        .color(log_line_color(line)),
                                )
                                .wrap(),
                            );
                        }
                    });
            });

        if copy_log {
            self.copy_log_to_clipboard();
        }
        if clear_log {
            self.log.clear();
        }
    }

    fn draw_single_tab(&mut self, ui: &mut Ui) {
        let mut start = false;
        let mut stop = false;
        let mut queue_item = false;
        let mut open_picker = false;

        let available_height = ui.available_height();

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(48.0, 26.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.label(RichText::new("Game").size(11.0).color(MUTED));
                        },
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Browse games").clicked() {
                            open_picker = true;
                        }
                        if !self.game_input.is_empty() && subtle_button(ui, "Clear", false) {
                            self.game_input.clear();
                        }
                        ui.add(
                            TextEdit::singleline(&mut self.game_input)
                                .margin(Margin::symmetric(8, 5))
                                .hint_text("Optional (auto-detected from link)")
                                .desired_width(ui.available_width().max(120.0)),
                        );
                    });
                });

                let (resolved_game, hint) = games::resolve_input(&self.game_input);
                if !hint.is_empty() {
                    ui.horizontal(|ui| {
                        ui.add_space(56.0);
                        let color = if resolved_game.is_some() {
                            GREEN
                        } else {
                            YELLOW
                        };
                        ui.label(RichText::new(&hint).size(10.5).color(color));
                    });
                }

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(48.0, 26.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.label(RichText::new("Item").size(11.0).color(MUTED));
                        },
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !self.item_input.is_empty() && subtle_button(ui, "Clear", false) {
                            self.item_input.clear();
                        }
                        let response = ui.add(
                            TextEdit::singleline(&mut self.item_input)
                                .margin(Margin::symmetric(8, 5))
                                .hint_text(
                                    "Steam Workshop URL or file ID (multiple IDs go to Batch)",
                                )
                                .desired_width(ui.available_width().max(120.0)),
                        );
                        if self.focus_item {
                            response.request_focus();
                            self.focus_item = false;
                        }
                        if response.lost_focus()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter))
                        {
                            start = true;
                        }
                    });
                });

                ui.add_space(12.0);
                let has_item = self.single_item.is_some();
                let (title, subtitle, description, fileid, status, busy) = {
                    let item = self.single_item.as_ref();
                    (
                        item.map(|item| item.title.clone())
                            .unwrap_or_else(|| "No item loaded".to_string()),
                        item.map(|item| {
                            if let Some(game) = games::name_for(item.appid) {
                                format!("{game}  ·  App {}  ·  File {}", item.appid, item.fileid)
                            } else {
                                format!("App {}  ·  File {}", item.appid, item.fileid)
                            }
                        })
                        .unwrap_or_default(),
                        item.map(|item| item.description.clone())
                            .unwrap_or_default(),
                        item.map(|item| item.fileid),
                        item.map(|item| item.status.clone())
                            .unwrap_or_else(|| self.single_status.clone()),
                        self.single_run.running || self.single_resolving,
                    )
                };
                let preview = fileid.and_then(|id| self.previews.get(&id).cloned());
                let placeholder = if self.single_resolving {
                    "Loading..."
                } else {
                    "No preview"
                };
                let desc_max_height = (available_height - 210.0).clamp(96.0, 260.0);

                Frame::NONE
                    .fill(CARD_BG)
                    .corner_radius(4.0)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .inner_margin(14)
                    .show(ui, |ui| {
                        let min_card_height = if has_item {
                            (available_height - 175.0).clamp(140.0, 280.0)
                        } else {
                            120.0
                        };
                        ui.set_min_height(min_card_height);
                        ui.horizontal_top(|ui| {
                            draw_preview(ui, preview.as_deref(), 120.0, placeholder);
                            ui.add_space(14.0);
                            ui.vertical(|ui| {
                                ui.set_width(ui.available_width().max(140.0));
                                if has_item {
                                    ui.add(
                                        Label::new(
                                            RichText::new(&title).size(16.5).strong().color(TEXT),
                                        )
                                        .truncate(),
                                    );
                                    if !subtitle.is_empty() {
                                        ui.add_space(2.0);
                                        ui.label(
                                            RichText::new(&subtitle)
                                                .monospace()
                                                .size(10.5)
                                                .color(BLUE),
                                        );
                                    }
                                    ui.add_space(8.0);
                                    let text = if description.is_empty() {
                                        if busy {
                                            "Loading item details...".to_string()
                                        } else {
                                            "No description provided by the author.".to_string()
                                        }
                                    } else {
                                        description
                                    };
                                    ScrollArea::vertical()
                                        .max_height(desc_max_height)
                                        .auto_shrink([false, true])
                                        .show(ui, |ui| {
                                            ui.add(
                                                Label::new(
                                                    RichText::new(text).size(12.0).color(MUTED),
                                                )
                                                .wrap(),
                                            );
                                        });
                                } else {
                                    ui.add_space(24.0);
                                    ui.label(
                                        RichText::new(if self.single_resolving {
                                            "Resolving Workshop item..."
                                        } else {
                                            "No item loaded"
                                        })
                                        .size(16.0)
                                        .strong()
                                        .color(if self.single_resolving { BLUE } else { MUTED }),
                                    );
                                    ui.add_space(4.0);
                                    ui.add(
                                        Label::new(
                                            RichText::new(
                                                "Paste a Steam Workshop URL or file ID above and press Download. Collections and multiple IDs are sent to Batch Download automatically.",
                                            )
                                            .size(11.5)
                                            .color(DIM),
                                        )
                                        .wrap(),
                                    );
                                }
                            });
                        });
                    });

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    let can_start = !self.single_run.running
                        && !self.queue_run.running
                        && !self.single_resolving
                        && !self.login_running;
                    if primary_button(ui, "Download Item", can_start, 144.0, 34.0) {
                        start = true;
                    }
                    if ui
                        .add_enabled(
                            !self.item_input.trim().is_empty(),
                            Button::new("Add to Batch").min_size(Vec2::new(98.0, 34.0)),
                        )
                        .clicked()
                    {
                        queue_item = true;
                    }
                    if ui
                        .add_enabled(
                            self.single_run.running || self.single_resolving,
                            Button::new("Stop").min_size(Vec2::new(66.0, 34.0)),
                        )
                        .clicked()
                    {
                        stop = true;
                    }

                    ui.add_space(10.0);
                    let value = self.single_progress.unwrap_or(0.0);
                    let active = self.single_run.running || self.single_resolving;
                    let color = status_color(&status);
                    let status_text = if active && value > 0.0 {
                        format!("{} ({:.0}%)", nice(&status), value * 100.0)
                    } else {
                        nice(&status)
                    };
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(&status_text).size(11.5).strong().color(color));
                        ui.add_space(8.0);
                        let bar_width = ui.available_width().max(80.0);
                        draw_progress_bar(ui, value, active, color, bar_width, 10.0);
                    });
                });

                if !self.single_message.trim().is_empty() {
                    ui.add_space(6.0);
                    let message_color = status_color(&self.single_status);
                    ui.add(
                        Label::new(
                            RichText::new(&self.single_message)
                                .size(11.5)
                                .color(message_color),
                        )
                        .wrap(),
                    );
                }
            });

        if open_picker {
            self.game_search.clear();
            self.game_picker_open = true;
        }
        if queue_item {
            self.add_single_input_to_queue();
        }
        if start {
            self.begin_single();
        }
        if stop {
            self.stop_single();
        }
    }

    fn draw_batch_tab(&mut self, ui: &mut Ui) {
        let mut add = false;
        let mut import = false;
        let mut export = false;
        let mut open_output = false;
        let mut start = false;
        let mut stop = false;
        let mut clear = false;

        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Add to Queue").clicked() {
                    add = true;
                }
                let response = ui.add(
                    TextEdit::singleline(&mut self.batch_input)
                        .margin(Margin::symmetric(8, 5))
                        .hint_text("Paste Workshop URLs, collection links, or file IDs...")
                        .desired_width(ui.available_width().max(140.0)),
                );
                if response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                    add = true;
                }
            });
        });

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let can_start = !self.queue_run.running
                && !self.single_run.running
                && !self.login_running
                && !self.items.is_empty();
            if primary_button(ui, "Start Download", can_start, 138.0, 32.0) {
                start = true;
            }
            if ui
                .add_enabled(
                    self.queue_run.running,
                    Button::new("Stop").min_size(Vec2::new(62.0, 32.0)),
                )
                .clicked()
            {
                stop = true;
            }
            let has_finished = self
                .items
                .iter()
                .any(|item| matches!(item.status.as_str(), "done" | "failed" | "cancelled"));
            if ui
                .add_enabled(
                    !self.queue_run.running && has_finished,
                    Button::new("Clear Finished").min_size(Vec2::new(0.0, 32.0)),
                )
                .clicked()
            {
                clear = true;
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Open Folder").clicked() {
                    open_output = true;
                }
                if ui
                    .add_enabled(!self.items.is_empty(), Button::new("Export"))
                    .clicked()
                {
                    export = true;
                }
                if ui.button("Import").clicked() {
                    import = true;
                }
            });
        });

        if !self.items.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new(self.summary()).size(11.0).color(MUTED));
        }
        ui.add_space(8.0);

        if self.items.is_empty() {
            Frame::NONE
                .fill(CARD_BG)
                .corner_radius(4.0)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .inner_margin(24)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.set_min_height(ui.available_height().max(120.0));
                    ui.centered_and_justified(|ui| {
                        ui.vertical_centered(|ui| {
                            ui.label(
                                RichText::new("Queue is empty")
                                    .size(15.5)
                                    .strong()
                                    .color(MUTED),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(
                                    "Paste Workshop URLs, collection links, or file IDs above, or import a text list.",
                                )
                                .size(11.5)
                                .color(DIM),
                            );
                        });
                    });
                });
        } else {
            let mut actions = Vec::new();
            let queue_running = self.queue_run.running;
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for index in 0..self.items.len() {
                        let id = self.items[index].id;
                        let appid = self.items[index].appid;
                        let fileid = self.items[index].fileid;
                        let title = self.items[index].title.clone();
                        let description = self.items[index].description.clone();
                        let status = self.items[index].status.clone();
                        let detail = self.items[index].detail.clone();
                        let progress = self.items[index].progress;
                        let preview = self.previews.get(&fileid).cloned();
                        let active = is_active(&status);
                        let color = status_color(&status);
                        let can_up = !queue_running && index > 0;
                        let can_down = !queue_running && index + 1 < self.items.len();
                        let can_cancel = active || status == "queued";

                        Frame::NONE
                            .fill(CARD_BG)
                            .corner_radius(4.0)
                            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                            .inner_margin(10)
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    draw_preview(ui, preview.as_deref(), 54.0, "");
                                    ui.add_space(6.0);
                                    let controls_reserve = 320.0;
                                    ui.vertical(|ui| {
                                        ui.set_width(
                                            (ui.available_width() - controls_reserve).max(160.0),
                                        );
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(format!("{:>2}.", index + 1))
                                                    .monospace()
                                                    .size(10.5)
                                                    .color(DIM),
                                            );
                                            ui.add(
                                                Label::new(
                                                    RichText::new(&title)
                                                        .size(13.5)
                                                        .strong()
                                                        .color(TEXT),
                                                )
                                                .truncate(),
                                            );
                                        });
                                        let meta = if let Some(game) = games::name_for(appid) {
                                            format!("{game}  ·  App {appid}  ·  File {fileid}")
                                        } else {
                                            format!("App {appid}  ·  File {fileid}")
                                        };
                                        ui.add(
                                            Label::new(
                                                RichText::new(meta)
                                                    .monospace()
                                                    .size(10.0)
                                                    .color(MUTED),
                                            )
                                            .truncate(),
                                        );
                                        let short = short_description(&description, 150);
                                        if !short.is_empty() {
                                            ui.add(
                                                Label::new(
                                                    RichText::new(short).size(10.5).color(DIM),
                                                )
                                                .truncate(),
                                            );
                                        }
                                    });
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .add_enabled(
                                                !queue_running,
                                                Button::new("Remove").small(),
                                            )
                                            .clicked()
                                        {
                                            actions.push(RowAction::Remove(id));
                                        }
                                        if ui
                                            .add_enabled(can_down, Button::new("Down").small())
                                            .clicked()
                                        {
                                            actions.push(RowAction::MoveDown(id));
                                        }
                                        if ui
                                            .add_enabled(can_up, Button::new("Up").small())
                                            .clicked()
                                        {
                                            actions.push(RowAction::MoveUp(id));
                                        }
                                        if ui
                                            .add_enabled(can_cancel, Button::new("Cancel").small())
                                            .clicked()
                                        {
                                            actions.push(RowAction::Cancel(id));
                                        }
                                        ui.add_space(6.0);
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(124.0, 38.0),
                                            Layout::top_down(Align::RIGHT),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(nice(&status))
                                                        .size(11.0)
                                                        .strong()
                                                        .color(color),
                                                )
                                                .on_hover_text(if detail.is_empty() {
                                                    nice(&status)
                                                } else {
                                                    detail.clone()
                                                });
                                                let value = if status == "done" {
                                                    1.0
                                                } else {
                                                    progress.unwrap_or(0.0)
                                                };
                                                draw_progress_bar(
                                                    ui, value, active, color, 118.0, 6.0,
                                                );
                                            },
                                        );
                                    });
                                });
                            });
                        ui.add_space(4.0);
                    }
                });
            for action in actions {
                self.apply_row_action(action);
            }
        }

        if add {
            self.add_batch_input_to_queue();
        }
        if import {
            self.import_list();
        }
        if export {
            self.export_queue();
        }
        if open_output {
            self.open_output();
        }
        if start {
            self.start_queue();
        }
        if stop {
            self.stop_queue();
        }
        if clear {
            self.clear_finished();
        }
    }

    fn draw_settings(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            return;
        }
        let busy = self.login_running || self.queue_run.running || self.single_run.running;
        let mut close = ctx.input(|input| input.key_pressed(egui::Key::Escape));
        let mut save = false;
        let mut login_now = false;
        let mut browse = false;
        let mut open_folder = false;

        egui::Window::new("Account & Settings")
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .default_width(470.0)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(RichText::new("Steam account").size(13.0).strong());
                ui.add(
                    TextEdit::singleline(&mut self.settings_draft.username)
                        .margin(Margin::symmetric(8, 5))
                        .hint_text("Steam username")
                        .desired_width(f32::INFINITY),
                );
                ui.checkbox(
                    &mut self.settings_draft.anonymous,
                    "Use anonymous mode (no account)",
                );
                ui.label(
                    RichText::new(
                        "Anonymous mode downloads public items only. Signing in caches a Steam Guard token for later downloads.",
                    )
                    .size(10.5)
                    .color(DIM),
                );

                ui.add_space(10.0);
                ui.label(RichText::new("Output folder").size(13.0).strong());
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Browse").clicked() {
                            browse = true;
                        }
                        ui.add(
                            TextEdit::singleline(&mut self.settings_draft.output_dir)
                                .margin(Margin::symmetric(8, 5))
                                .desired_width(ui.available_width().max(180.0)),
                        );
                    });
                });
                ui.label(
                    RichText::new("Downloaded items are stored in APPID/FILEID folders here.")
                        .size(10.5)
                        .color(DIM),
                );

                ui.add_space(10.0);
                ui.label(RichText::new("Provider").size(13.0).strong());
                ComboBox::from_id_salt("settings-provider")
                    .selected_text(provider_label(&self.settings_draft.provider))
                    .width(150.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.settings_draft.provider,
                            "steamcmd".to_string(),
                            "SteamCMD",
                        );
                        ui.selectable_value(
                            &mut self.settings_draft.provider,
                            "ggntw".to_string(),
                            "GGNetwork",
                        );
                    });
                ui.checkbox(
                    &mut self.settings_draft.auto_open,
                    "Open the output folder when a download finishes",
                );

                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, "Save", true, 84.0, 28.0) {
                        save = true;
                    }
                    if ui
                        .add(Button::new("Cancel").min_size(Vec2::new(68.0, 28.0)))
                        .clicked()
                    {
                        close = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let can_login = !self.settings_draft.anonymous
                            && !self.settings_draft.username.trim().is_empty()
                            && !busy;
                        if ui
                            .add_enabled(can_login, Button::new("Login now"))
                            .clicked()
                        {
                            login_now = true;
                        }
                        if ui.button("Open folder").clicked() {
                            open_folder = true;
                        }
                    });
                });
            });

        if browse {
            let mut dialog = rfd::FileDialog::new();
            let current = util::expand_path(&self.settings_draft.output_dir);
            if current.is_dir() {
                dialog = dialog.set_directory(&current);
            }
            if let Some(path) = dialog.pick_folder() {
                self.settings_draft.output_dir = path.to_string_lossy().into_owned();
            }
        }
        if open_folder {
            let path = util::expand_path(&self.settings_draft.output_dir);
            if !path.as_os_str().is_empty() {
                let _ = fs::create_dir_all(&path);
                util::open_path(&path);
            }
        }
        if save {
            self.apply_draft();
            self.settings_open = false;
            self.push_log("[settings] saved");
            self.flash("Settings saved.");
        }
        if login_now {
            self.apply_draft();
            self.settings_open = false;
            self.open_manual_login();
        }
        if close {
            self.settings_open = false;
        }
    }

    fn draw_game_picker(&mut self, ctx: &egui::Context) {
        if !self.game_picker_open {
            return;
        }
        let mut close = ctx.input(|input| input.key_pressed(egui::Key::Escape));
        let mut chosen: Option<String> = None;
        egui::Window::new("Choose a game")
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(true)
            .default_width(430.0)
            .default_height(420.0)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.add(
                    TextEdit::singleline(&mut self.game_search)
                        .margin(Margin::symmetric(8, 5))
                        .hint_text("Search by game name or App ID...")
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(6.0);
                ScrollArea::vertical()
                    .max_height(330.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let results = games::search(&self.game_search, 300);
                        if results.is_empty() {
                            ui.label(
                                RichText::new("No matching game. Paste an App ID instead.")
                                    .size(11.0)
                                    .color(MUTED),
                            );
                        }
                        for game in results {
                            let label = format!("{}  ({})", game.name, game.appid);
                            if ui.selectable_label(false, label).clicked() {
                                chosen = Some(format!("{} ({})", game.name, game.appid));
                            }
                        }
                    });
                ui.add_space(6.0);
                if ui.button("Close").clicked() {
                    close = true;
                }
            });
        if let Some(value) = chosen {
            self.game_input = value;
            self.game_picker_open = false;
        } else if close {
            self.game_picker_open = false;
        }
    }

    fn draw_login_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.login_dialog.take() else {
            return;
        };
        let mut submit = false;
        let mut cancel = ctx.input(|input| input.key_pressed(egui::Key::Escape));
        let title = if dialog.manual {
            "Steam Login"
        } else {
            "Steam Login Required"
        };

        egui::Window::new(title)
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .default_width(380.0)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(if dialog.manual {
                        "Sign in to Steam."
                    } else {
                        "SteamCMD needs credentials before it can continue."
                    })
                    .size(12.0)
                    .color(TEXT),
                );
                if !dialog.suggested.is_empty() && dialog.manual {
                    ui.label(
                        RichText::new(format!("Account: {}", dialog.suggested))
                            .size(10.5)
                            .color(MUTED),
                    );
                }
                ui.add_space(6.0);
                ui.label(RichText::new("Username").size(10.5).color(MUTED));
                let user_response = ui.add(
                    TextEdit::singleline(&mut dialog.username)
                        .margin(Margin::symmetric(8, 5))
                        .hint_text("Steam username")
                        .desired_width(f32::INFINITY),
                );
                ui.label(RichText::new("Password").size(10.5).color(MUTED));
                let password_response = ui.add(
                    TextEdit::singleline(&mut dialog.password)
                        .margin(Margin::symmetric(8, 5))
                        .password(true)
                        .hint_text("Password")
                        .desired_width(f32::INFINITY),
                );
                if let Some(error) = &dialog.error {
                    ui.label(RichText::new(error).size(10.5).color(RED));
                }
                ui.label(
                    RichText::new(
                        "The password is passed straight to SteamCMD and is never saved. Steam Guard codes are prompted in the next dialog.",
                    )
                    .size(10.0)
                    .color(DIM),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, "Sign In", true, 84.0, 28.0) {
                        submit = true;
                    }
                    if ui
                        .add(Button::new("Cancel").min_size(Vec2::new(68.0, 28.0)))
                        .clicked()
                    {
                        cancel = true;
                    }
                });
                let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
                if (user_response.lost_focus() || password_response.lost_focus()) && enter {
                    submit = true;
                }
            });

        if submit {
            let username = dialog.username.trim().to_string();
            if username.is_empty() {
                dialog.error = Some("Enter your Steam username.".to_string());
                self.login_dialog = Some(dialog);
                return;
            }
            let password = std::mem::take(&mut dialog.password);
            if let Some(reply) = dialog.reply.take() {
                self.settings.username = username.clone();
                self.settings_dirty = true;
                let _ = reply.send(BridgeReply::Login(Some((username, password))));
            } else {
                self.start_login(&username, &password);
            }
            self.login_dialog = None;
        } else if cancel {
            if let Some(reply) = dialog.reply.take() {
                let _ = reply.send(BridgeReply::Login(None));
            }
            self.login_dialog = None;
        } else {
            self.login_dialog = Some(dialog);
        }
    }

    fn draw_guard_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.guard_dialog.take() else {
            return;
        };
        let mut submit = false;
        let mut cancel = ctx.input(|input| input.key_pressed(egui::Key::Escape));

        egui::Window::new("Steam Guard")
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .default_width(360.0)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(
                        "Enter the Steam Guard code sent to your email or shown in the Steam mobile app.",
                    )
                    .size(12.0)
                    .color(TEXT),
                );
                ui.add_space(6.0);
                let response = ui.add(
                    TextEdit::singleline(&mut dialog.code)
                        .margin(Margin::symmetric(8, 5))
                        .hint_text("Guard code")
                        .desired_width(f32::INFINITY),
                );
                if let Some(error) = &dialog.error {
                    ui.label(RichText::new(error).size(10.5).color(RED));
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, "Submit", true, 84.0, 28.0) {
                        submit = true;
                    }
                    if ui
                        .add(Button::new("Cancel").min_size(Vec2::new(68.0, 28.0)))
                        .clicked()
                    {
                        cancel = true;
                    }
                });
                if response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                    submit = true;
                }
            });

        if submit {
            let code = dialog.code.trim().replace(' ', "");
            if code.is_empty() {
                dialog.error = Some("Enter the Steam Guard code.".to_string());
                self.guard_dialog = Some(dialog);
                return;
            }
            let _ = dialog.reply.send(BridgeReply::Guard(Some(code)));
            self.guard_dialog = None;
        } else if cancel {
            let _ = dialog.reply.send(BridgeReply::Guard(None));
            self.guard_dialog = None;
        } else {
            self.guard_dialog = Some(dialog);
        }
    }
}

impl eframe::App for WorkshopApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.closing.is_none() && ctx.input(|input| input.viewport().close_requested()) {
            self.cancel_all();
            self.save_window_size(ctx);
            self.save_settings();
            self.closing = Some(Instant::now());
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        if let Some(started) = self.closing {
            let busy = self.queue_run.running || self.single_run.running || self.login_running;
            if !busy || started.elapsed() > Duration::from_secs(3) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }

        self.drain_events(ctx);
        self.poll_clipboard(ctx);

        if self
            .notice
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() > Duration::from_secs(6))
        {
            self.notice = None;
        }
        if self.settings_dirty && self.settings_saved_at.elapsed() > Duration::from_secs(1) {
            self.save_settings();
        }

        self.draw_header(ctx);
        self.draw_status_bar(ctx);
        self.draw_log_panel(ctx);

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(BG).inner_margin(Margin::symmetric(16, 12)))
            .show(ctx, |ui| {
                let batch_label = if self.items.is_empty() {
                    "Batch Download".to_string()
                } else {
                    format!("Batch Download ({})", self.items.len())
                };
                let bar_resp = ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if tab_button(ui, self.tab == Tab::Single, "Item Download") {
                        self.tab = Tab::Single;
                    }
                    if tab_button(ui, self.tab == Tab::Batch, &batch_label) {
                        self.tab = Tab::Batch;
                    }
                });
                let baseline_y = bar_resp.response.rect.bottom();
                ui.painter().line_segment(
                    [
                        egui::pos2(ui.min_rect().left(), baseline_y),
                        egui::pos2(ui.max_rect().right(), baseline_y),
                    ],
                    Stroke::new(1.0_f32, BORDER_SUBTLE),
                );
                ui.add_space(10.0);
                match self.tab {
                    Tab::Single => self.draw_single_tab(ui),
                    Tab::Batch => self.draw_batch_tab(ui),
                }
            });

        if self.any_modal_open() {
            let screen = ctx.screen_rect();
            egui::Area::new(egui::Id::new("modal-backdrop"))
                .order(egui::Order::Middle)
                .fixed_pos(screen.min)
                .show(ctx, |ui| {
                    let (_, response) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
                    ui.painter()
                        .rect_filled(screen, 0.0, Color32::from_black_alpha(128));
                    let _ = response;
                });
        }

        self.draw_settings(ctx);
        self.draw_game_picker(ctx);
        self.draw_login_dialog(ctx);
        self.draw_guard_dialog(ctx);

        let focused = ctx.input(|input| input.focused);
        let animating = self.has_visible_gif();
        if animating
            || self.queue_run.running
            || self.single_run.running
            || self.login_running
            || self.single_resolving
            || self.closing.is_some()
        {
            ctx.request_repaint_after(Duration::from_millis(50));
        } else if self.notice.is_some() || (focused && self.clipboard.is_some()) {
            ctx.request_repaint_after(Duration::from_millis(600));
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        BG.to_normalized_gamma_f32()
    }

    #[cfg(not(windows))]
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.cancel_all();
        self.save_settings();
    }

    #[cfg(windows)]
    fn on_exit(&mut self) {
        self.cancel_all();
        self.save_settings();
    }
}

fn setup_style(ctx: &egui::Context) {
    // Windows reports its light theme, which would replace the style set below.
    ctx.set_theme(egui::Theme::Dark);
    let mut style = (*ctx.style()).clone();
    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = BG;
    style.visuals.window_fill = CARD_BG;
    style.visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
    style.visuals.window_corner_radius = CornerRadius::same(6);
    style.visuals.menu_corner_radius = CornerRadius::same(4);
    style.visuals.extreme_bg_color = INPUT_BG;
    style.visuals.faint_bg_color = CARD_ALT;
    style.visuals.code_bg_color = INPUT_BG;
    style.visuals.hyperlink_color = BLUE;
    style.visuals.warn_fg_color = YELLOW;
    style.visuals.error_fg_color = RED;
    style.visuals.selection.bg_fill = Color32::from_rgb(0x24, 0x4d, 0x69);
    style.visuals.selection.stroke = Stroke::new(1.0_f32, BLUE);
    style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    style.visuals.widgets.noninteractive.bg_fill = CARD_BG;
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    style.visuals.widgets.noninteractive.corner_radius = CornerRadius::same(4);
    style.visuals.widgets.inactive.bg_fill = BTN_BG;
    style.visuals.widgets.inactive.weak_bg_fill = BTN_BG;
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    style.visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    style.visuals.widgets.inactive.corner_radius = CornerRadius::same(4);
    style.visuals.widgets.hovered.bg_fill = BTN_HOVER;
    style.visuals.widgets.hovered.weak_bg_fill = BTN_HOVER;
    style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BLUE);
    style.visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
    style.visuals.widgets.hovered.corner_radius = CornerRadius::same(4);
    style.visuals.widgets.active.bg_fill = BTN_ACTIVE;
    style.visuals.widgets.active.weak_bg_fill = BTN_ACTIVE;
    style.visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, BLUE);
    style.visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT);
    style.visuals.widgets.active.corner_radius = CornerRadius::same(4);
    style.visuals.widgets.open.bg_fill = BTN_HOVER;
    style.visuals.widgets.open.weak_bg_fill = BTN_HOVER;
    style.visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, BLUE);
    style.visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT);
    style.visuals.widgets.open.corner_radius = CornerRadius::same(4);
    style.visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);
    style.spacing.item_spacing = Vec2::new(8.0, 6.0);
    style.spacing.button_padding = Vec2::new(10.0, 5.0);
    style.spacing.window_margin = Margin::same(16);
    style.spacing.interact_size.y = 26.0;
    ctx.set_style(style);
}

/// Groups of font files. The first file that exists in each group is loaded.
#[cfg(not(windows))]
fn cjk_fonts() -> Vec<Vec<PathBuf>> {
    let candidates = [
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJKsc-Regular.otf",
        "/usr/share/fonts/truetype/noto/NotoSansCJKsc-Regular.otf",
        "/usr/share/fonts/truetype/unifont/unifont.ttf",
    ];
    vec![candidates.map(PathBuf::from).to_vec()]
}

/// Windows has no single font for Chinese, Japanese and Korean.
#[cfg(windows)]
fn cjk_fonts() -> Vec<Vec<PathBuf>> {
    let fonts = crate::windows::fonts_dir();
    vec![
        [
            "msyh.ttc",
            "msjh.ttc",
            "simsun.ttc",
            "YuGothM.ttc",
            "msgothic.ttc",
        ]
        .map(|name| fonts.join(name))
        .to_vec(),
        vec![fonts.join("malgun.ttf")],
    ]
}

fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    for (index, candidates) in cjk_fonts().into_iter().enumerate() {
        let Some(bytes) = candidates.iter().find_map(|path| fs::read(path).ok()) else {
            continue;
        };
        let name = format!("system-cjk-{index}");
        fonts
            .font_data
            .insert(name.clone(), Arc::new(FontData::from_owned(bytes)));
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            if let Some(list) = fonts.families.get_mut(&family) {
                list.push(name.clone());
            }
        }
    }
    ctx.set_fonts(fonts);
}

fn load_logo(ctx: &egui::Context) -> Option<TextureHandle> {
    let bytes = include_bytes!("../assets/workshopdl-linux-128.png");
    let image = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (width, height) = image.dimensions();
    let color =
        egui::ColorImage::from_rgba_unmultiplied([width as usize, height as usize], image.as_raw());
    Some(ctx.load_texture("app-logo", color, TextureOptions::LINEAR))
}

fn spawn_resolve_worker(
    tx: Sender<AppEvent>,
    ctx: egui::Context,
    rx: Arc<Mutex<Receiver<ResolveJob>>>,
    name: String,
) {
    let _ = thread::Builder::new().name(name).spawn(move || loop {
        let job = match rx.lock() {
            Ok(guard) => match guard.recv() {
                Ok(job) => job,
                Err(_) => break,
            },
            Err(_) => break,
        };
        match job {
            ResolveJob::Item {
                purpose,
                token,
                fileid,
                appid,
            } => perform_resolve(purpose, token, fileid, appid, &tx, &ctx),
            ResolveJob::Titles { appid, fileids } => perform_titles(appid, fileids, &tx, &ctx),
        }
    });
}

fn spawn_preview_worker(
    tx: Sender<AppEvent>,
    ctx: egui::Context,
    rx: Arc<Mutex<Receiver<PreviewJob>>>,
    name: String,
) {
    let _ = thread::Builder::new().name(name).spawn(move || loop {
        let job = match rx.lock() {
            Ok(guard) => match guard.recv() {
                Ok(job) => job,
                Err(_) => break,
            },
            Err(_) => break,
        };
        match workshop_api::fetch_preview_bytes(&job.url)
            .ok()
            .and_then(|bytes| decode_preview(&bytes))
        {
            Some(decoded) => {
                let _ = tx.send(AppEvent::Preview {
                    fileid: job.fileid,
                    decoded,
                });
            }
            None => {
                let _ = tx.send(AppEvent::PreviewFailed { fileid: job.fileid });
            }
        }
        ctx.request_repaint();
    });
}

fn perform_resolve(
    purpose: ResolvePurpose,
    token: u64,
    fileid: u64,
    appid_hint: Option<u64>,
    tx: &Sender<AppEvent>,
    ctx: &egui::Context,
) {
    let mut resolved = Resolved {
        purpose,
        token,
        fileid,
        appid: appid_hint,
        title: None,
        description: String::new(),
        preview_url: String::new(),
        is_collection: false,
        children: Vec::new(),
        resolve_error: None,
        detail_error: None,
    };

    let (collection, details_result) = thread::scope(|scope| {
        let collection_handle = scope.spawn(|| workshop_api::get_collection_details(fileid));
        let details_handle = scope.spawn(|| workshop_api::get_published_file_details(&[fileid]));
        let collection = collection_handle
            .join()
            .unwrap_or(workshop_api::CollectionInfo {
                is_collection: false,
                children: Vec::new(),
                error: Some("Collection lookup interrupted".to_string()),
            });
        let details = details_handle
            .join()
            .unwrap_or_else(|_| Err("Details lookup interrupted".to_string()));
        (collection, details)
    });

    if collection.is_collection {
        resolved.is_collection = true;
        resolved.children = collection.children;
    } else if let Some(error) = collection.error {
        resolved.resolve_error = Some(error);
    }

    match details_result {
        Ok(items) if !items.is_empty() => {
            let item = &items[0];
            if let Some(appid) = workshop_api::item_appid(item) {
                resolved.appid = Some(appid);
            }
            resolved.title = item
                .get("title")
                .and_then(Value::as_str)
                .filter(|title| !title.trim().is_empty())
                .map(str::to_string);
            resolved.preview_url = item
                .get("preview_url")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if workshop_api::item_result_code(item) != 1 {
                resolved.detail_error = workshop_api::item_error_message(item);
            }

            let mut api_description = item
                .get("file_description")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_string();
            let short = api_description.trim().len() < 40;
            let scrape = !resolved.is_collection
                && (api_description.is_empty() || (purpose == ResolvePurpose::Single && short));
            if scrape {
                let scraped = workshop_api::get_item_description(fileid);
                if scraped.len() > api_description.len() {
                    api_description = scraped;
                }
            }
            resolved.description = workshop_api::clean_description(&api_description);
        }
        Ok(_) => {}
        Err(error) => {
            if resolved.resolve_error.is_none() {
                resolved.resolve_error = Some(error);
            }
        }
    }

    let _ = tx.send(AppEvent::Resolved(resolved));
    ctx.request_repaint();
}

fn perform_titles(
    appid: Option<u64>,
    fileids: Vec<u64>,
    tx: &Sender<AppEvent>,
    ctx: &egui::Context,
) {
    let mut metas = Vec::new();
    let mut scraped = 0usize;
    for chunk in fileids.chunks(100) {
        match workshop_api::get_published_file_details(chunk) {
            Ok(items) => {
                for item in items {
                    let Some(fileid) = item.get("publishedfileid").and_then(value_u64) else {
                        continue;
                    };
                    let title = item
                        .get("title")
                        .and_then(Value::as_str)
                        .filter(|title| !title.trim().is_empty())
                        .map(str::to_string);
                    let mut description = workshop_api::clean_description(
                        item.get("file_description")
                            .and_then(Value::as_str)
                            .unwrap_or_default(),
                    );
                    if description.is_empty() && scraped < 8 {
                        let candidate = workshop_api::get_item_description(fileid);
                        if !candidate.is_empty() {
                            description = workshop_api::clean_description(&candidate);
                            scraped += 1;
                        }
                    }
                    metas.push(ItemMeta {
                        fileid,
                        appid: workshop_api::item_appid(&item).or(appid),
                        title,
                        description,
                        preview_url: item
                            .get("preview_url")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                    });
                }
            }
            Err(error) => {
                let _ = tx.send(AppEvent::Log(format!(
                    "[queue] title lookup failed: {error}"
                )));
            }
        }
    }
    let _ = tx.send(AppEvent::Titles(metas));
    ctx.request_repaint();
}

fn decode_preview(bytes: &[u8]) -> Option<DecodedPreview> {
    let format = image::guess_format(bytes).ok()?;
    if format == image::ImageFormat::Gif {
        let decoder = image::codecs::gif::GifDecoder::new(Cursor::new(bytes)).ok()?;
        let mut frames = Vec::new();
        let mut delays = Vec::new();
        for frame in decoder.into_frames().take(60) {
            let Ok(frame) = frame else {
                continue;
            };
            let (numerator, denominator) = frame.delay().numer_denom_ms();
            let millis = if denominator == 0 {
                100
            } else {
                (u64::from(numerator) / u64::from(denominator)).clamp(20, 1000)
            };
            let buffer = frame.into_buffer();
            let image = image::DynamicImage::ImageRgba8(buffer).thumbnail(PREVIEW_MAX, PREVIEW_MAX);
            let rgba = image.to_rgba8();
            let (width, height) = rgba.dimensions();
            frames.push(egui::ColorImage::from_rgba_unmultiplied(
                [width as usize, height as usize],
                rgba.as_raw(),
            ));
            delays.push(Duration::from_millis(millis));
        }
        if frames.len() > 1 {
            return Some(DecodedPreview::Gif { frames, delays });
        }
        return frames.pop().map(DecodedPreview::Image);
    }

    let image = image::load_from_memory(bytes).ok()?;
    let image = image.thumbnail(PREVIEW_MAX, PREVIEW_MAX);
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    Some(DecodedPreview::Image(
        egui::ColorImage::from_rgba_unmultiplied([width as usize, height as usize], rgba.as_raw()),
    ))
}

fn draw_preview(ui: &mut Ui, preview: Option<&PreviewData>, size: f32, placeholder: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(4), INPUT_BG);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0_f32, BORDER_SUBTLE),
        egui::StrokeKind::Inside,
    );
    if let Some(data) = preview {
        if let Some(texture) = current_texture(data) {
            let uv = cover_uv(texture.size_vec2());
            ui.put(
                rect.shrink(1.0),
                egui::Image::new(texture)
                    .fit_to_exact_size(Vec2::splat(size - 2.0))
                    .uv(uv)
                    .corner_radius(3.0),
            );
            return;
        }
    }
    let text = if placeholder.is_empty() {
        "No preview"
    } else {
        placeholder
    };
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(if size > 80.0 { 11.0 } else { 8.5 }),
        DIM,
    );
}

fn draw_status_pill(ui: &mut Ui, text: &str, dot_color: Color32, text_color: Color32) {
    let font = FontId::proportional(11.0);
    let galley = ui.fonts(|fonts| fonts.layout_no_wrap(text.to_string(), font, text_color));
    let width = galley.size().x + 30.0;
    let height = 24.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(12), CARD_BG);
    painter.rect_stroke(
        rect,
        CornerRadius::same(12),
        Stroke::new(1.0_f32, BORDER_SUBTLE),
        egui::StrokeKind::Inside,
    );
    painter.circle_filled(
        egui::pos2(rect.left() + 12.0, rect.center().y),
        3.2,
        dot_color,
    );
    let text_pos = egui::pos2(rect.left() + 20.0, rect.center().y - galley.size().y * 0.5);
    painter.galley(text_pos, galley, text_color);
}

fn subtle_button(ui: &mut Ui, text: &str, active: bool) -> bool {
    let font = FontId::proportional(11.0);
    let text_width = ui.fonts(|fonts| {
        fonts
            .layout_no_wrap(text.to_string(), font.clone(), MUTED)
            .size()
            .x
    });
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(text_width + 16.0, 22.0), egui::Sense::click());
    let hovered = response.hovered();
    let pressed = response.is_pointer_button_down_on();
    let fill = if pressed {
        BTN_ACTIVE
    } else if hovered {
        BTN_HOVER
    } else if active {
        BTN_BG
    } else {
        Color32::TRANSPARENT
    };
    let stroke_color = if hovered {
        BORDER
    } else if active {
        BORDER_SUBTLE
    } else {
        Color32::TRANSPARENT
    };
    let text_color = if hovered || active { TEXT } else { MUTED };
    let painter = ui.painter();
    if fill != Color32::TRANSPARENT {
        painter.rect_filled(rect, CornerRadius::same(4), fill);
    }
    if stroke_color != Color32::TRANSPARENT {
        painter.rect_stroke(
            rect,
            CornerRadius::same(4),
            Stroke::new(1.0_f32, stroke_color),
            egui::StrokeKind::Inside,
        );
    }
    painter.text(rect.center(), Align2::CENTER_CENTER, text, font, text_color);
    response.clicked()
}

fn draw_progress_bar(
    ui: &mut Ui,
    value: f32,
    active: bool,
    color: Color32,
    width: f32,
    height: f32,
) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
    let radius = CornerRadius::same((height / 2.0).round() as u8);
    let painter = ui.painter();
    painter.rect_filled(rect, radius, INPUT_BG);
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(1.0_f32, BORDER_SUBTLE),
        egui::StrokeKind::Inside,
    );

    let inner = rect.shrink(1.0);
    if value > 0.0 {
        let clamped = value.clamp(0.0, 1.0);
        let fill_width = (inner.width() * clamped).max(height.min(inner.width()));
        let fill_rect = egui::Rect::from_min_size(inner.min, Vec2::new(fill_width, inner.height()));
        painter.rect_filled(fill_rect, radius, color);
    } else if active {
        let time = ui.input(|input| input.time) as f32;
        let segment = (inner.width() * 0.28).max(24.0).min(inner.width());
        let travel = (inner.width() - segment).max(0.0);
        let phase = (time * 0.75) % 2.0;
        let t = if phase <= 1.0 { phase } else { 2.0 - phase };
        let start_x = inner.left() + travel * t;
        let fill_rect = egui::Rect::from_min_size(
            egui::pos2(start_x, inner.top()),
            Vec2::new(segment, inner.height()),
        );
        painter.rect_filled(fill_rect, radius, color);
    }
}

fn log_line_color(line: &str) -> Color32 {
    let lower = line.to_ascii_lowercase();
    if lower.starts_with("[failed]")
        || lower.starts_with("[steamcmd:err]")
        || lower.contains("error!")
        || lower.contains("failed:")
    {
        RED
    } else if lower.starts_with("[done]") || lower.contains("finished ->") {
        GREEN
    } else if lower.starts_with("[auth]")
        || lower.starts_with("[session]")
        || lower.starts_with("[provider]")
    {
        BLUE
    } else {
        LOG_TEXT
    }
}

fn current_texture(data: &PreviewData) -> Option<&TextureHandle> {
    match data {
        PreviewData::Image(texture) => Some(texture),
        PreviewData::Gif {
            frames,
            delays,
            started,
        } => {
            if frames.is_empty() {
                return None;
            }
            let total: Duration = delays.iter().copied().sum();
            if total.is_zero() {
                return frames.first();
            }
            let total_seconds = total.as_secs_f64();
            if total_seconds <= 0.0 {
                return frames.first();
            }
            let elapsed_seconds = started.elapsed().as_secs_f64() % total_seconds;
            let elapsed = Duration::from_secs_f64(elapsed_seconds);
            let mut accumulated = Duration::ZERO;
            for (index, delay) in delays.iter().enumerate() {
                accumulated += *delay;
                if elapsed < accumulated {
                    return frames.get(index).or_else(|| frames.last());
                }
            }
            frames.last()
        }
        PreviewData::None => None,
    }
}

fn cover_uv(size: Vec2) -> egui::Rect {
    if size.x <= 0.0 || size.y <= 0.0 {
        return egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
    }
    let aspect = size.x / size.y;
    if aspect > 1.0 {
        let width = 1.0 / aspect;
        egui::Rect::from_min_max(
            egui::pos2((1.0 - width) / 2.0, 0.0),
            egui::pos2((1.0 + width) / 2.0, 1.0),
        )
    } else {
        let height = aspect;
        egui::Rect::from_min_max(
            egui::pos2(0.0, (1.0 - height) / 2.0),
            egui::pos2(1.0, (1.0 + height) / 2.0),
        )
    }
}

fn primary_button(ui: &mut Ui, text: &str, enabled: bool, min_width: f32, height: f32) -> bool {
    let font = FontId::proportional(13.0);
    let text_width = ui.fonts(|fonts| {
        fonts
            .layout_no_wrap(text.to_string(), font.clone(), ACCENT_DARK)
            .size()
            .x
    });
    let width = (text_width + 28.0).max(min_width);
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), sense);
    let hovered = enabled && response.hovered();
    let pressed = enabled && response.is_pointer_button_down_on();
    let fill = if !enabled {
        Color32::from_rgb(0x3a, 0x47, 0x24)
    } else if pressed {
        Color32::from_rgb(0x86, 0xaa, 0x05)
    } else if hovered {
        Color32::from_rgb(0xb8, 0xe0, 0x1a)
    } else {
        ACCENT
    };
    let text_color = if enabled {
        ACCENT_DARK
    } else {
        Color32::from_rgb(0x84, 0x91, 0x6a)
    };
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(4), fill);
    painter.text(rect.center(), Align2::CENTER_CENTER, text, font, text_color);
    if hovered {
        painter.rect_stroke(
            rect,
            CornerRadius::same(4),
            Stroke::new(1.0_f32, Color32::from_rgb(0xd8, 0xf6, 0x72)),
            egui::StrokeKind::Inside,
        );
    }
    response.clicked()
}

fn tab_button(ui: &mut Ui, selected: bool, text: &str) -> bool {
    let font = FontId::proportional(13.0);
    let text_width = ui.fonts(|fonts| {
        fonts
            .layout_no_wrap(text.to_string(), font.clone(), TEXT)
            .size()
            .x
    });
    let width = (text_width + 28.0).max(124.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 32.0), egui::Sense::click());
    let hovered = response.hovered();
    let fill = if selected {
        CARD_BG
    } else if hovered {
        CARD_ALT
    } else {
        Color32::TRANSPARENT
    };
    let painter = ui.painter();
    if fill != Color32::TRANSPARENT {
        painter.rect_filled(
            rect,
            CornerRadius {
                nw: 4,
                ne: 4,
                sw: 0,
                se: 0,
            },
            fill,
        );
    }
    if selected {
        painter.rect_filled(
            egui::Rect::from_min_size(
                egui::pos2(rect.left(), rect.bottom() - 2.0),
                Vec2::new(rect.width(), 2.0),
            ),
            CornerRadius::same(0),
            ACCENT,
        );
    }
    let color = if selected || hovered { TEXT } else { MUTED };
    painter.text(rect.center(), Align2::CENTER_CENTER, text, font, color);
    response.clicked()
}

fn status_color(status: &str) -> Color32 {
    match status {
        "done" => GREEN,
        "failed" => RED,
        "cancelled" => DIM,
        "downloading" | "verifying" => BLUE,
        "queued" | "resolving" => YELLOW,
        _ => MUTED,
    }
}

fn is_active(status: &str) -> bool {
    matches!(status, "downloading" | "verifying")
}

fn nice(text: &str) -> String {
    let mut characters = text.chars();
    match characters.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), characters.as_str()),
        None => String::new(),
    }
}

fn provider_label(provider: &str) -> &'static str {
    if provider == "ggntw" {
        "GGNetwork"
    } else {
        "SteamCMD"
    }
}

fn short_description(text: &str, max_chars: usize) -> String {
    let cleaned = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.chars().count() <= max_chars {
        return cleaned;
    }
    let mut out = cleaned.chars().take(max_chars).collect::<String>();
    out.push('…');
    out
}

fn is_progress_line(text: &str) -> bool {
    let trimmed = text.trim();
    let Some(rest) = trimmed.strip_prefix('[') else {
        return false;
    };
    let Some(end) = rest.find(']') else {
        return false;
    };
    let inner = &rest[..end];
    !inner.is_empty()
        && inner
            .chars()
            .all(|character| character.is_ascii_digit() || character == '%' || character == ' ')
}

fn appid_from_url(text: &str) -> Option<u64> {
    if text.contains("steamcommunity.com") && (text.contains("/app/") || text.contains("appid=")) {
        workshop_api::extract_app_id(text)
    } else {
        None
    }
}

fn parse_appid_fileid(line: &str) -> Option<(u64, u64)> {
    let (appid, fileid) = line.split_once(':')?;
    if appid.is_empty() || fileid.is_empty() {
        return None;
    }
    if !appid.chars().all(|character| character.is_ascii_digit())
        || !fileid.chars().all(|character| character.is_ascii_digit())
    {
        return None;
    }
    Some((appid.parse().ok()?, fileid.parse().ok()?))
}

fn value_u64(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_i64().and_then(|number| u64::try_from(number).ok()))
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
}

fn staged_item_on_disk(project: &Path, appid: u64, fileid: u64) -> Option<PathBuf> {
    let steamcmd = util::steamcmd_dir(project);
    let mut candidates = vec![
        steamcmd
            .join("Steam")
            .join("steamapps")
            .join("workshop")
            .join("content")
            .join(appid.to_string())
            .join(fileid.to_string()),
        steamcmd
            .join("steamapps")
            .join("workshop")
            .join("content")
            .join(appid.to_string())
            .join(fileid.to_string()),
    ];
    if let Ok(entries) = fs::read_dir(&steamcmd) {
        for entry in entries.flatten() {
            if entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                candidates.push(
                    entry
                        .path()
                        .join("steamapps")
                        .join("workshop")
                        .join("content")
                        .join(appid.to_string())
                        .join(fileid.to_string()),
                );
            }
        }
    }
    for candidate in candidates {
        if candidate.is_dir() && util::dir_has_files(&candidate) {
            return Some(candidate);
        }
        if candidate.is_file()
            && candidate
                .metadata()
                .map(|metadata| metadata.len() > 0)
                .unwrap_or(false)
        {
            return Some(candidate);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "fetches live Steam Community pages"]
    fn resolves_live_item_with_description() {
        let (tx, rx) = mpsc::channel();
        let ctx = egui::Context::default();
        perform_resolve(ResolvePurpose::Single, 1, 3863, None, &tx, &ctx);
        let event = rx
            .recv_timeout(Duration::from_secs(60))
            .expect("resolve timed out");
        let AppEvent::Resolved(resolved) = event else {
            panic!("unexpected event");
        };
        assert_eq!(resolved.appid, Some(440));
        assert!(
            resolved
                .title
                .as_deref()
                .unwrap_or_default()
                .contains("Work Accident"),
            "{:?}",
            resolved.title
        );
        assert!(
            resolved.description.contains("UPDATE"),
            "{}",
            resolved.description
        );
        assert!(!resolved.description.contains('<'), "markup leaked");
        assert!(!resolved.preview_url.is_empty());
    }
}

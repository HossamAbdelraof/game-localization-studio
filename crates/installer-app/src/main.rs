#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Game Language Installer: shows which installed games have a translation,
//! downloads it, installs it, and restores the originals.
use eframe::egui;
use game_translation_adapters::{InstalledGame, game_title, installed_games, resolve_game_root};
use game_translation_app_ui::{MUTED, OK, WARN};
use game_translation_catalog_core::{CatalogClient, PackSummary};
use game_translation_installer_core::{
    BACKUP_FOLDER, InstalledPackStatus, Restored, install_pack, installed_status, read_archive_manifest,
    restore_originals, set_aside_backups,
};
use game_translation_lab_core::visual_text;
use game_translation_pack::game_id_from_title;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, Sender, channel},
};

/// Set `CATALOG_URL` when building a release that talks to a hosted catalog.
const DEFAULT_CATALOG: &str = match option_env!("CATALOG_URL") {
    Some(url) if !url.is_empty() => url,
    _ => "http://127.0.0.1:3000",
};

struct Game {
    id: String,
    info: InstalledGame,
    installed: Result<Vec<InstalledPackStatus>, String>,
}

impl Game {
    fn new(info: InstalledGame) -> Self {
        let installed = installed_status(&info.path, &info.path.join(BACKUP_FOLDER));
        Self { id: game_id_from_title(&info.title), info, installed }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Availability {
    Install,
    Installed,
    Update,
    Repair,
}

fn availability(installed: &[InstalledPackStatus], pack: &PackSummary) -> Availability {
    match installed.iter().find(|p| p.locale == pack.locale) {
        None => Availability::Install,
        Some(p) if p.pack_sha256.eq_ignore_ascii_case(&pack.sha256) => {
            if p.broken { Availability::Repair } else { Availability::Installed }
        }
        Some(_) => Availability::Update,
    }
}

enum Msg {
    Games(Vec<Game>),
    Catalog(Result<Vec<PackSummary>, String>),
    Installed(Result<usize, String>),
    Restored(Result<Restored, String>),
}

enum Action {
    Install(PathBuf, PackSummary),
    InstallIntoFolder(PackSummary),
    InstallZip(PathBuf, String),
    Restore(PathBuf),
    RemoveFolder(PathBuf),
    ResetRecord(PathBuf),
}

struct Status {
    /// Already translated and shaped for display.
    text: String,
    /// The technical message behind a problem, in English.
    detail: String,
    problem: bool,
    /// A game whose install record or backups can be set aside.
    reset: Option<PathBuf>,
}

/// What a technical error means for the user and what to do next.
fn advice(error: &str) -> (&'static str, &'static str) {
    const ADVICE: [(&[&str], &str, &str); 11] = [
        (&["different game version"], "This translation is for another version of the game. Update the game, or wait for a new translation.", "هذه الترجمة لإصدار آخر من اللعبة. حدّث اللعبة أو انتظر ترجمة جديدة."),
        (&["changed since install"], "The game changed after the install. Press Restore original files, then install again.", "تغيّرت ملفات اللعبة بعد التثبيت. اضغط «استعادة الملفات الأصلية» ثم ثبّت من جديد."),
        (&["original backup", "backup exists without journal", "already matches translation"], "The saved originals cannot be trusted. Verify the game files in its store, reset the install record, then install again.", "النسخ الأصلية المحفوظة غير موثوقة. تحقق من ملفات اللعبة من المتجر، ثم أعد ضبط سجل التثبيت وثبّت من جديد."),
        (&["requires an https://"], "Use a database address that starts with https://", "استخدم عنوان قاعدة بيانات يبدأ بـ https://"),
        (&["unreachable", "catalog answered"], "The database did not answer. Check the connection and the address, or install from a ZIP file.", "قاعدة البيانات لا ترد. تأكد من الاتصال والعنوان، أو ثبّت من ملف ZIP."),
        (&["executables", "unsafe pack path"], "This pack is not safe and was refused. Do not use it.", "هذه الحزمة غير آمنة ورُفضت. لا تستخدمها."),
        (&["too large"], "This pack is too large for the installer.", "هذه الحزمة أكبر من الحد المسموح."),
        (&["checksum", "Zip", "zip", "manifest", "patch size", "pack file missing"], "The pack file is damaged. Download it again.", "ملف الحزمة تالف. حمّله مرة أخرى."),
        (&["game file is missing"], "A game file is missing. Check that this is the right game folder.", "ملف من ملفات اللعبة غير موجود. تأكد أن هذا هو مجلد اللعبة الصحيح."),
        (&["os error 5)", "os error 32)", "os error 33)"], "A file is locked. Close the game and its launcher; if it persists, run the installer as administrator.", "أحد الملفات مقفل. أغلق اللعبة ومتجرها، وإن تكرر الخطأ شغّل المثبّت كمسؤول."),
        (&["os error 112)"], "The disk is full. Free some space and try again.", "القرص ممتلئ. وفّر مساحة ثم أعد المحاولة."),
    ];
    ADVICE
        .iter()
        .find(|(needles, ..)| needles.iter().any(|n| error.contains(n)))
        .map_or(("Close the game and try again.", "أغلق اللعبة ثم أعد المحاولة."), |&(_, en, ar)| (en, ar))
}

/// Shaped text is in display order, so it must be broken into lines before
/// shaping or egui would wrap it bottom to top.
fn arabic(text: &str) -> String {
    let mut wrapped = String::new();
    let mut width = 0;
    for word in text.split(' ') {
        let length = word.chars().count();
        if width > 0 && width + length > 80 {
            wrapped.push('\n');
            width = 0;
        } else if width > 0 {
            wrapped.push(' ');
            width += 1;
        }
        wrapped.push_str(word);
        width += length;
    }
    visual_text(&wrapped)
}

/// A wrapping row that starts from the right in Arabic.
fn row(ui: &mut egui::Ui, english: bool, add: impl FnOnce(&mut egui::Ui)) {
    let layout = if english {
        egui::Layout::left_to_right(egui::Align::Center)
    } else {
        egui::Layout::right_to_left(egui::Align::Center)
    };
    let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(size, layout.with_main_wrap(true), add);
}

/// A column aligned to the reading side.
fn column(ui: &mut egui::Ui, english: bool, add: impl FnOnce(&mut egui::Ui)) {
    let align = if english { egui::Align::Min } else { egui::Align::Max };
    ui.with_layout(egui::Layout::top_down(align), add);
}

struct InstallerApp {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    english: bool,
    busy: bool,
    /// The game being changed, for the advice shown if it fails.
    working: Option<PathBuf>,
    status: Option<Status>,
    games: Option<Vec<Game>>,
    /// Folders added by hand, kept between runs.
    folders: Vec<PathBuf>,
    catalog_url: String,
    /// The address the shown listing came from.
    loaded_url: String,
    catalog: Option<Result<Vec<PackSummary>, String>>,
    search: String,
}

fn settings_path() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("GameLanguageInstaller").join("settings.json")
}

fn find_games(folders: &[PathBuf]) -> Vec<Game> {
    let mut found = installed_games();
    for folder in folders.iter().filter(|f| f.is_dir()) {
        let path = resolve_game_root(folder);
        if !found.iter().any(|g| g.path == path) {
            found.push(InstalledGame { title: game_title(&path), store: "", path });
        }
    }
    found.into_iter().map(Game::new).collect()
}

impl InstallerApp {
    fn new() -> Self {
        let (tx, rx) = channel();
        let saved: serde_json::Value =
            fs::read(settings_path()).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        Self {
            tx,
            rx,
            english: saved["english"].as_bool().unwrap_or(false),
            busy: false,
            working: None,
            status: None,
            games: None,
            folders: serde_json::from_value(saved["folders"].clone()).unwrap_or_default(),
            catalog_url: saved["catalog_url"].as_str().filter(|u| !u.is_empty()).unwrap_or(DEFAULT_CATALOG).into(),
            loaded_url: String::new(),
            catalog: None,
            search: String::new(),
        }
    }

    fn save_settings(&self) {
        let path = settings_path();
        let _ = path.parent().map(fs::create_dir_all);
        let value = serde_json::json!({"english": self.english, "folders": self.folders, "catalog_url": self.catalog_url});
        let _ = fs::write(path, serde_json::to_vec_pretty(&value).unwrap_or_default());
    }

    fn t(&self, en: &str, ar: &str) -> String {
        if self.english { en.to_owned() } else { arabic(ar) }
    }

    fn spawn(&self, ctx: &egui::Context, work: impl FnOnce() -> Msg + Send + 'static) {
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(work());
            ctx.request_repaint();
        });
    }

    fn refresh(&mut self, ctx: &egui::Context) {
        self.catalog = None;
        self.loaded_url = self.catalog_url.clone();
        self.refresh_games(ctx);
        let client = CatalogClient::new(&self.catalog_url);
        self.spawn(ctx, move || Msg::Catalog(client.list_packs(None)));
    }

    fn refresh_games(&self, ctx: &egui::Context) {
        let folders = self.folders.clone();
        self.spawn(ctx, move || Msg::Games(find_games(&folders)));
    }

    fn receive(&mut self, ctx: &egui::Context) {
        while let Ok(message) = self.rx.try_recv() {
            match message {
                Msg::Games(games) => self.games = Some(games),
                Msg::Catalog(result) => self.catalog = Some(result),
                Msg::Installed(result) => {
                    let done = result.map(|_| self.t("Translation installed", "تم تثبيت الترجمة"));
                    self.finished(ctx, done, "Install stopped", "توقف التثبيت");
                }
                Msg::Restored(result) => {
                    let done = result.map(|done| {
                        let text = self.t("Original files restored", "تمت استعادة الملفات الأصلية");
                        if done.skipped.is_empty() {
                            return text;
                        }
                        let kept = self.t("Files changed by a game update were left as they are", "ملفات غيّرها تحديث اللعبة تُركت كما هي");
                        format!("{text}\n{kept}: {}", done.skipped.join(", "))
                    });
                    self.finished(ctx, done, "Restore stopped", "توقفت الاستعادة");
                }
            }
        }
    }

    fn finished(&mut self, ctx: &egui::Context, result: Result<String, String>, en_error: &str, ar_error: &str) {
        self.busy = false;
        let game = self.working.take();
        match result {
            Ok(text) => self.status = Some(Status { text, detail: String::new(), problem: false, reset: None }),
            Err(error) => self.fail(en_error, ar_error, error, game),
        }
        self.refresh_games(ctx);
    }

    fn fail(&mut self, en: &str, ar: &str, error: String, game: Option<PathBuf>) {
        let (hint_en, hint_ar) = advice(&error);
        let text = format!("{}\n{}", self.t(en, ar), self.t(hint_en, hint_ar));
        let reset = game.filter(|_| {
            ["original backup", "backup exists without journal", "already matches translation"]
                .iter()
                .any(|n| error.contains(n))
        });
        self.status = Some(Status { text, detail: error, problem: true, reset });
    }

    fn perform(&mut self, action: Action, ctx: &egui::Context) {
        match action {
            Action::Install(game, pack) => {
                self.working = Some(game.clone());
                let client = CatalogClient::new(&self.catalog_url);
                self.start("Downloading and installing…", "جارٍ التحميل والتثبيت…");
                self.spawn(ctx, move || {
                    Msg::Installed(client.download(&pack).and_then(|zip| install_pack(&zip, &game, &game.join(BACKUP_FOLDER))))
                });
            }
            Action::InstallIntoFolder(pack) => {
                let Some(folder) = rfd::FileDialog::new().pick_folder() else { return };
                let game = resolve_game_root(&folder);
                if game_id_from_title(&game_title(&game)) != pack.game_id && !self.confirm_other_game(&pack.game_title, &game) {
                    return;
                }
                if !self.folders.contains(&folder) {
                    self.folders.push(folder);
                    self.save_settings();
                }
                self.perform(Action::Install(game, pack), ctx);
            }
            Action::RemoveFolder(path) => {
                self.folders.retain(|f| resolve_game_root(f) != path && f != &path);
                self.save_settings();
                self.refresh_games(ctx);
            }
            Action::InstallZip(game, id) => {
                let Some(zip) = rfd::FileDialog::new().add_filter("ZIP", &["zip"]).pick_file() else { return };
                match read_archive_manifest(&zip) {
                    Err(error) => self.fail("Pack rejected", "الحزمة مرفوضة", error, None),
                    Ok(manifest) => {
                        let scripts = manifest.files.iter().any(|f| f.path.to_ascii_lowercase().ends_with(".rpy"));
                        if (manifest.game_id == id || self.confirm_other_game(&manifest.game_title, &game))
                            && (!scripts || self.confirm(
                                "This pack contains Ren'Py scripts, which run code inside the game. Install it only if you trust who sent it. Continue?",
                                "هذه الحزمة تحتوي على ملفات Ren'Py تشغّل أوامر داخل اللعبة. لا تثبتها إلا إذا كنت تثق بمصدرها. هل تريد المتابعة؟",
                            ))
                        {
                            self.working = Some(game.clone());
                            self.start("Installing…", "جارٍ التثبيت…");
                            self.spawn(ctx, move || {
                                let zip = fs::read(&zip).map_err(|e| e.to_string());
                                Msg::Installed(zip.and_then(|zip| install_pack(&zip, &game, &game.join(BACKUP_FOLDER))))
                            });
                        }
                    }
                }
            }
            Action::Restore(game) => {
                self.working = Some(game.clone());
                self.start("Restoring…", "جارٍ الاستعادة…");
                self.spawn(ctx, move || Msg::Restored(restore_originals(&game, &game.join(BACKUP_FOLDER))));
            }
            Action::ResetRecord(game) => {
                if !self.confirm(
                    "First verify the game files in its store (Steam: Verify integrity of game files). The install record and saved originals are moved aside, not deleted. Continue?",
                    "تحقق أولاً من ملفات اللعبة من المتجر (في Steam: التحقق من سلامة ملفات اللعبة). سيُنقل سجل التثبيت والنسخ المحفوظة جانباً دون حذفها. هل تريد المتابعة؟",
                ) {
                    return;
                }
                match set_aside_backups(&game) {
                    Ok(aside) => {
                        let text = format!("{}\n{}", self.t("Install record reset. The old one is in:", "أُعيد ضبط سجل التثبيت. السجل القديم في:"), aside.display());
                        self.status = Some(Status { text, detail: String::new(), problem: false, reset: None });
                    }
                    Err(error) => self.fail("Reset failed", "تعذرت إعادة الضبط", error, None),
                }
                self.refresh_games(ctx);
            }
        }
    }

    fn start(&mut self, en: &str, ar: &str) {
        self.busy = true;
        self.status = Some(Status { text: self.t(en, ar), detail: String::new(), problem: false, reset: None });
    }

    fn confirm_other_game(&self, title: &str, game: &Path) -> bool {
        self.confirm(
            &format!("This pack is for \"{title}\". Install it into this folder anyway?\n{}", game.display()),
            &format!("هذه الحزمة للعبة «{title}». هل تريد تثبيتها في هذا المجلد؟\n{}", game.display()),
        )
    }

    fn confirm(&self, en: &str, ar: &str) -> bool {
        // The system dialog shapes Arabic itself, so it gets the plain text.
        rfd::MessageDialog::new().set_title("Game Language Installer").set_description(if self.english { en } else { ar })
            .set_level(rfd::MessageLevel::Warning).set_buttons(rfd::MessageButtons::YesNo).show() == rfd::MessageDialogResult::Yes
    }

    fn game_row(&self, ui: &mut egui::Ui, game: &Game, action: &mut Option<Action>) {
        let path = &game.info.path;
        let english = self.english;
        ui.group(|ui| {
            ui.set_width(ui.available_width());
            column(ui, english, |ui| {
                row(ui, english, |ui| {
                    ui.label(egui::RichText::new(visual_text(&game.info.title)).size(19.0).strong());
                    ui.colored_label(MUTED, game.info.store);
                });
                ui.colored_label(MUTED, path.display().to_string());
                let installed = match &game.installed {
                    Ok(installed) => installed.as_slice(),
                    Err(error) => {
                        ui.colored_label(WARN, self.t("The install record cannot be read.", "تعذرت قراءة سجل التثبيت."));
                        ui.colored_label(MUTED, error);
                        let button = egui::Button::new(self.t("Reset the install record…", "إعادة ضبط سجل التثبيت…"));
                        if ui.add_enabled(!self.busy, button).clicked() {
                            *action = Some(Action::ResetRecord(path.clone()));
                        }
                        return;
                    }
                };
                let packs: Vec<&PackSummary> = match &self.catalog {
                    Some(Ok(packs)) => packs.iter().filter(|p| p.game_id == game.id).collect(),
                    _ => Vec::new(),
                };
                ui.add_enabled_ui(!self.busy, |ui| {
                    for pack in &packs {
                        row(ui, english, |ui| {
                            let state = availability(installed, pack);
                            let (en, ar, color) = match state {
                                Availability::Install => ("Translation available", "ترجمة متاحة", OK),
                                Availability::Installed => ("Translation installed", "الترجمة مثبتة", OK),
                                Availability::Update => ("Update available", "يوجد تحديث للترجمة", WARN),
                                Availability::Repair => ("The game changed: install the translation again", "تغيّرت اللعبة: أعد تثبيت الترجمة", WARN),
                            };
                            ui.colored_label(color, self.t(en, ar));
                            ui.label(format!("{} v{}", pack.locale, pack.latest_version));
                            let button = match state {
                                Availability::Install => self.t("Download and install", "تحميل وتثبيت"),
                                Availability::Update => self.t("Update", "تحديث"),
                                Availability::Repair => self.t("Reinstall", "إعادة التثبيت"),
                                Availability::Installed => return,
                            };
                            if ui.button(button).clicked() {
                                *action = Some(Action::Install(path.clone(), (*pack).clone()));
                            }
                        });
                    }
                    for local in installed.iter().filter(|i| !packs.iter().any(|p| p.locale == i.locale)) {
                        row(ui, english, |ui| {
                            if local.broken {
                                ui.colored_label(WARN, self.t("The game changed: install the translation again", "تغيّرت اللعبة: أعد تثبيت الترجمة"));
                            } else {
                                ui.colored_label(OK, self.t("Translation installed", "الترجمة مثبتة"));
                            }
                            ui.label(format!("{} {}", local.locale, local.release));
                        });
                    }
                    if packs.is_empty() && installed.is_empty() {
                        let text = match &self.catalog {
                            Some(Ok(_)) => self.t("Not translated yet", "غير مترجمة حتى الآن"),
                            Some(Err(_)) => self.t("Offline — you can install from a ZIP file", "بدون اتصال — يمكنك التثبيت من ملف ZIP"),
                            None => self.t("Checking…", "جارٍ الفحص…"),
                        };
                        ui.colored_label(MUTED, text);
                    }
                    row(ui, english, |ui| {
                        if !installed.is_empty() && ui.button(self.t("Restore original files", "استعادة الملفات الأصلية")).clicked() {
                            *action = Some(Action::Restore(path.clone()));
                        }
                        if ui.button(self.t("Install from a ZIP file…", "تثبيت من ملف ZIP…")).clicked() {
                            *action = Some(Action::InstallZip(path.clone(), game.id.clone()));
                        }
                        if game.info.store.is_empty() && ui.button(self.t("Remove from list", "إزالة من القائمة")).clicked() {
                            *action = Some(Action::RemoveFolder(path.clone()));
                        }
                    });
                });
            });
        });
    }
}

impl eframe::App for InstallerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.receive(ctx);
        // Closing now would leave the game half installed.
        if self.busy && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        let english = self.english;
        let mut action = None;
        egui::TopBottomPanel::top("header").show(ctx, |ui| {
            ui.add_space(8.0);
            row(ui, english, |ui| {
                ui.heading(self.t("Game Language Installer", "مثبّت لغات الألعاب"));
                let buttons = if english {
                    egui::Layout::right_to_left(egui::Align::Center)
                } else {
                    egui::Layout::left_to_right(egui::Align::Center)
                };
                ui.with_layout(buttons, |ui| {
                    let other = if self.english { visual_text("العربية") } else { "English".into() };
                    if ui.button(other).clicked() {
                        self.english = !self.english;
                        self.status = None;
                        self.save_settings();
                    }
                    if ui.add_enabled(!self.busy, egui::Button::new(self.t("Refresh", "تحديث القائمة"))).clicked() {
                        self.refresh(ctx);
                    }
                    if ui.add_enabled(!self.busy, egui::Button::new(self.t("Add a game folder…", "إضافة مجلد لعبة…"))).clicked() {
                        if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                            if !self.folders.contains(&folder) {
                                self.folders.push(folder);
                            }
                            self.save_settings();
                            self.refresh_games(ctx);
                        }
                    }
                });
            });
            ui.add_space(4.0);
        });
        egui::TopBottomPanel::bottom("footer").show(ctx, |ui| {
            column(ui, english, |ui| {
                if let Some(status) = &self.status {
                    row(ui, english, |ui| {
                        if self.busy {
                            ui.spinner();
                        }
                        ui.colored_label(if status.problem { WARN } else { OK }, &status.text);
                    });
                    if !status.detail.is_empty() {
                        ui.colored_label(MUTED, &status.detail);
                    }
                    if let Some(game) = &status.reset {
                        let button = egui::Button::new(self.t("Reset the install record…", "إعادة ضبط سجل التثبيت…"));
                        if ui.add_enabled(!self.busy, button).clicked() {
                            action = Some(Action::ResetRecord(game.clone()));
                        }
                    }
                }
                let mut changed = false;
                row(ui, english, |ui| {
                    ui.colored_label(MUTED, self.t("Database", "قاعدة البيانات"));
                    let field = egui::TextEdit::singleline(&mut self.catalog_url).desired_width(320.0);
                    changed = ui.add_enabled(!self.busy, field).lost_focus() && self.catalog_url != self.loaded_url;
                    if let Some(Err(error)) = &self.catalog {
                        ui.colored_label(WARN, self.t("Not connected", "غير متصل")).on_hover_text(error);
                        let (en, ar) = advice(error);
                        ui.colored_label(MUTED, self.t(en, ar));
                    }
                });
                if changed {
                    self.save_settings();
                    self.refresh(ctx);
                }
            });
        });
        egui::CentralPanel::default().show(ctx, |ui| {
            let hint = self.t("Search for a game", "ابحث عن لعبة");
            row(ui, english, |ui| {
                let align = if english { egui::Align::Min } else { egui::Align::Max };
                let field = egui::TextEdit::singleline(&mut self.search).hint_text(hint).horizontal_align(align);
                ui.add(field.desired_width(ui.available_width() * 0.6));
                // The field cannot join Arabic letters, so show what was typed.
                let shaped = visual_text(&self.search);
                if shaped != self.search {
                    ui.label(shaped);
                }
            });
            let query = game_id_from_title(&self.search);
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                column(ui, english, |ui| {
                    let Some(games) = &self.games else {
                        ui.spinner();
                        return;
                    };
                    ui.heading(self.t("Your games", "ألعابك"));
                    if games.is_empty() {
                        ui.label(self.t("No installed games were found. Add a game folder.", "لم يتم العثور على ألعاب مثبتة. أضف مجلد لعبة."));
                    }
                    for game in games.iter().filter(|g| g.id.contains(&query)) {
                        ui.push_id(&game.info.path, |ui| self.game_row(ui, game, &mut action));
                    }
                    let Some(Ok(packs)) = &self.catalog else { return };
                    let others: Vec<&PackSummary> = packs
                        .iter()
                        .filter(|p| p.game_id.contains(&query) && !games.iter().any(|g| g.id == p.game_id))
                        .collect();
                    if !others.is_empty() {
                        ui.heading(self.t("Other translated games", "ألعاب أخرى مترجمة"));
                        for pack in others {
                            row(ui, english, |ui| {
                                ui.label(format!("{} ({}) v{}", visual_text(&pack.game_title), pack.locale, pack.latest_version));
                                if ui.add_enabled(!self.busy, egui::Button::new(self.t("Choose folder & install…", "اختر المجلد وثبّت…"))).clicked() {
                                    action = Some(Action::InstallIntoFolder((*pack).clone()));
                                }
                            });
                        }
                    }
                });
            });
        });
        if let Some(action) = action {
            self.perform(action, ctx);
        }
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([980.0, 720.0]).with_min_inner_size([720.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Game Language Installer",
        options,
        Box::new(|cc| {
            game_translation_app_ui::setup(&cc.egui_ctx);
            let mut app = InstallerApp::new();
            app.refresh(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_catalog_archive_is_offered_as_an_update() {
        let pack = PackSummary {
            pack_id: "g--ar".into(), game_id: "g".into(), game_title: "G".into(), locale: "ar".into(),
            title: "G (ar)".into(), latest_version: 2, sha256: "bb".into(), archive_bytes: 1,
        };
        let installed = |sha: &str| InstalledPackStatus {
            locale: "ar".into(), release: "1".into(), pack_sha256: sha.into(), installed_files: 1, broken: false,
        };
        assert_eq!(availability(&[], &pack), Availability::Install);
        assert_eq!(availability(&[installed("aa")], &pack), Availability::Update);
        assert_eq!(availability(&[installed("BB")], &pack), Availability::Installed);
    }
}

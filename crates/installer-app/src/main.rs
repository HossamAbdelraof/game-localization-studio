#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Game Language Installer: shows which installed games have a translation,
//! downloads it, installs it, and restores the originals.
use eframe::egui;
use game_translation_adapters::{InstalledGame, game_title, installed_games, resolve_game_root};
use game_translation_app_ui::{MUTED, OK, WARN};
use game_translation_catalog_core::{CatalogClient, PackSummary};
use game_translation_installer_core::{
    BACKUP_FOLDER, InstalledPackStatus, install_pack, installed_status, read_archive_manifest, restore_originals,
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
    Some(url) => url,
    None => "http://127.0.0.1:3000",
};

struct Game {
    id: String,
    info: InstalledGame,
    installed: Result<Vec<InstalledPackStatus>, String>,
}

impl Game {
    fn new(info: InstalledGame) -> Self {
        let installed = installed_status(&info.path.join(BACKUP_FOLDER));
        Self { id: game_id_from_title(&info.title), info, installed }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Availability {
    Install,
    Installed,
    Update,
}

fn availability(installed: &[InstalledPackStatus], pack: &PackSummary) -> Availability {
    match installed.iter().find(|p| p.locale == pack.locale) {
        None => Availability::Install,
        Some(p) if p.pack_sha256.eq_ignore_ascii_case(&pack.sha256) => Availability::Installed,
        Some(_) => Availability::Update,
    }
}

enum Msg {
    Games(Vec<Game>),
    Catalog(Result<Vec<PackSummary>, String>),
    Installed(Result<usize, String>),
    Restored(Result<usize, String>),
}

enum Action {
    Install(PathBuf, PackSummary),
    InstallZip(PathBuf, String),
    Restore(PathBuf),
}

struct InstallerApp {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    english: bool,
    busy: bool,
    status: Option<(String, bool)>,
    games: Option<Vec<Game>>,
    /// Folders added by hand, kept between runs.
    folders: Vec<PathBuf>,
    catalog_url: String,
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
            status: None,
            games: None,
            folders: serde_json::from_value(saved["folders"].clone()).unwrap_or_default(),
            catalog_url: saved["catalog_url"].as_str().filter(|u| !u.is_empty()).unwrap_or(DEFAULT_CATALOG).into(),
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
        if self.english { en.to_owned() } else { visual_text(ar) }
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
                Msg::Installed(result) => self.finished(ctx, result, "Translation installed", "تم تثبيت الترجمة", "Install stopped", "توقف التثبيت"),
                Msg::Restored(result) => self.finished(ctx, result, "Original files restored", "تمت استعادة الملفات الأصلية", "Restore stopped", "توقفت الاستعادة"),
            }
        }
    }

    fn finished(&mut self, ctx: &egui::Context, result: Result<usize, String>, en: &str, ar: &str, en_error: &str, ar_error: &str) {
        self.busy = false;
        self.status = Some(match result {
            Ok(_) => (self.t(en, ar), false),
            Err(error) => (format!("{}: {error}", self.t(en_error, ar_error)), true),
        });
        self.refresh_games(ctx);
    }

    fn perform(&mut self, action: Action, ctx: &egui::Context) {
        match action {
            Action::Install(game, pack) => {
                let client = CatalogClient::new(&self.catalog_url);
                self.start("Downloading and installing…", "جارٍ التحميل والتثبيت…");
                self.spawn(ctx, move || {
                    Msg::Installed(client.download(&pack).and_then(|zip| install_pack(&zip, &game, &game.join(BACKUP_FOLDER))))
                });
            }
            Action::InstallZip(game, id) => {
                let Some(zip) = rfd::FileDialog::new().add_filter("ZIP", &["zip"]).pick_file() else { return };
                match read_archive_manifest(&zip) {
                    Err(error) => self.status = Some((format!("{}: {error}", self.t("Pack rejected", "الحزمة مرفوضة")), true)),
                    Ok(manifest) => {
                        if manifest.game_id == id || self.confirm_other_game(&manifest.game_title, &game) {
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
                self.start("Restoring…", "جارٍ الاستعادة…");
                self.spawn(ctx, move || Msg::Restored(restore_originals(&game, &game.join(BACKUP_FOLDER))));
            }
        }
    }

    fn start(&mut self, en: &str, ar: &str) {
        self.busy = true;
        self.status = Some((self.t(en, ar), false));
    }

    fn confirm_other_game(&self, title: &str, game: &Path) -> bool {
        // The system dialog shapes Arabic itself, so it gets the plain text.
        let text = if self.english {
            format!("This pack is for \"{title}\". Install it into this folder anyway?\n{}", game.display())
        } else {
            format!("هذه الحزمة للعبة «{title}». هل تريد تثبيتها في هذا المجلد؟\n{}", game.display())
        };
        rfd::MessageDialog::new().set_title("Game Language Installer").set_description(text)
            .set_level(rfd::MessageLevel::Warning).set_buttons(rfd::MessageButtons::YesNo).show() == rfd::MessageDialogResult::Yes
    }

    fn game_row(&self, ui: &mut egui::Ui, game: &Game, action: &mut Option<Action>) {
        let path = &game.info.path;
        ui.group(|ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new(visual_text(&game.info.title)).size(19.0).strong());
                ui.colored_label(MUTED, game.info.store);
            });
            ui.colored_label(MUTED, path.display().to_string());
            let installed = match &game.installed {
                Ok(installed) => installed.as_slice(),
                Err(error) => {
                    ui.colored_label(WARN, format!("{}: {error}", self.t("Install record is damaged", "سجل التثبيت تالف")));
                    return;
                }
            };
            let packs: Vec<&PackSummary> = match &self.catalog {
                Some(Ok(packs)) => packs.iter().filter(|p| p.game_id == game.id).collect(),
                _ => Vec::new(),
            };
            ui.add_enabled_ui(!self.busy, |ui| {
                for pack in &packs {
                    ui.horizontal_wrapped(|ui| {
                        let version = pack.latest_version;
                        let (en, ar, color) = match availability(installed, pack) {
                            Availability::Install => ("Translation available", "ترجمة متاحة", OK),
                            Availability::Installed => ("Translation installed", "الترجمة مثبتة", OK),
                            Availability::Update => ("Update available", "يوجد تحديث للترجمة", WARN),
                        };
                        ui.colored_label(color, self.t(en, ar));
                        ui.label(format!("{} v{version}", pack.locale));
                        let button = match availability(installed, pack) {
                            Availability::Install => self.t("Download and install", "تحميل وتثبيت"),
                            Availability::Update => self.t("Update", "تحديث"),
                            Availability::Installed => return,
                        };
                        if ui.button(button).clicked() {
                            *action = Some(Action::Install(path.clone(), (*pack).clone()));
                        }
                    });
                }
                for local in installed.iter().filter(|i| !packs.iter().any(|p| p.locale == i.locale)) {
                    ui.colored_label(OK, format!("{} {} {}", self.t("Translation installed", "الترجمة مثبتة"), local.locale, local.release));
                }
                if packs.is_empty() && installed.is_empty() {
                    match &self.catalog {
                        Some(Ok(_)) => ui.colored_label(MUTED, self.t("Not translated yet", "غير مترجمة حتى الآن")),
                        Some(Err(_)) => ui.colored_label(WARN, self.t("Could not check: no connection to the database", "تعذر الفحص: لا يوجد اتصال بقاعدة البيانات")),
                        None => ui.colored_label(MUTED, self.t("Checking…", "جارٍ الفحص…")),
                    };
                }
                ui.horizontal(|ui| {
                    if !installed.is_empty() && ui.button(self.t("Restore original files", "استعادة الملفات الأصلية")).clicked() {
                        *action = Some(Action::Restore(path.clone()));
                    }
                    if ui.button(self.t("Install from a ZIP file…", "تثبيت من ملف ZIP…")).clicked() {
                        *action = Some(Action::InstallZip(path.clone(), game.id.clone()));
                    }
                });
            });
        });
    }
}

impl eframe::App for InstallerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.receive(ctx);
        egui::TopBottomPanel::top("header").show(ctx, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.heading(self.t("Game Language Installer", "مثبّت لغات الألعاب"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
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
            if let Some((text, problem)) = &self.status {
                ui.horizontal_wrapped(|ui| {
                    if self.busy {
                        ui.spinner();
                    }
                    ui.colored_label(if *problem { WARN } else { OK }, text);
                });
            }
            ui.horizontal(|ui| {
                ui.colored_label(MUTED, self.t("Database", "قاعدة البيانات"));
                if ui.add(egui::TextEdit::singleline(&mut self.catalog_url).desired_width(320.0)).lost_focus() {
                    self.save_settings();
                    self.refresh(ctx);
                }
                if let Some(Err(error)) = &self.catalog {
                    ui.colored_label(WARN, self.t("Not connected", "غير متصل")).on_hover_text(error);
                }
            });
        });
        let mut action = None;
        egui::CentralPanel::default().show(ctx, |ui| {
            let hint = self.t("Search for a game", "ابحث عن لعبة");
            ui.add(egui::TextEdit::singleline(&mut self.search).hint_text(hint).desired_width(f32::INFINITY));
            let query = game_id_from_title(&self.search);
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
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
                        ui.label(format!("{} {} v{}", visual_text(&pack.game_title), pack.locale, pack.latest_version));
                    }
                }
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
            locale: "ar".into(), release: "1".into(), pack_sha256: sha.into(), installed_files: 1,
        };
        assert_eq!(availability(&[], &pack), Availability::Install);
        assert_eq!(availability(&[installed("aa")], &pack), Availability::Update);
        assert_eq!(availability(&[installed("BB")], &pack), Availability::Installed);
    }
}

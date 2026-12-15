use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use adw::prelude::*;
use gtk::glib;
use gtk4 as gtk;
use libadwaita as adw;

use cloudsave_core::{
    ChangeWatcher, Config, State, SyncCheck, SyncMode, SyncReport, Target, TransferControl,
    TransferStatus, WatchConfig, WatchEvent,
};

#[derive(Clone)]
struct SyncUi {
    title: gtk::Label,
    sub: gtk::Label,
    progress: gtk::ProgressBar,
    controls: adw::WrapBox,
    pause: gtk::Button,
    control: Rc<RefCell<Option<TransferControl>>>,
    btn: gtk::Button,
    banner: gtk::Box,
    symbol: gtk::Image,
    files: gtk::Label,
    size: gtk::Label,
    last_transfer: gtk::Label,
    last_success: gtk::Label,
    add_folder: gtk::Button,
    targets: Vec<TargetStatus>,
    errors: gtk::Expander,
    error_text: gtk::Label,
}

#[derive(Clone)]
struct TargetStatus {
    summary: gtk::Label,
    details: gtk::Expander,
    error_text: gtk::Label,
}

fn symbolic_icon(name: &str, size: i32) -> gtk::Image {
    let icon = gtk::Image::from_icon_name(name);
    icon.set_pixel_size(size);
    icon.set_valign(gtk::Align::Center);
    icon
}

fn stat_row(symbol: &str, caption: &str) -> (gtk::Box, gtk::Label) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    row.append(&symbolic_icon(symbol, 16));
    let value = gtk::Label::new(Some("—"));
    value.add_css_class("heading");
    let name = gtk::Label::new(Some(caption));
    name.add_css_class("supporting-text");
    name.set_hexpand(true);
    name.set_xalign(0.0);
    name.set_wrap(true);
    row.append(&name);
    row.append(&value);
    (row, value)
}

fn error_details() -> (gtk::Expander, gtk::Label) {
    let expander = gtk::Expander::new(Some("Fehlerdetails"));
    expander.set_visible(false);
    let text = gtk::Label::new(None);
    text.set_xalign(0.0);
    text.set_wrap(true);
    text.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    text.set_selectable(true);
    expander.set_child(Some(&text));
    (expander, text)
}

fn update_stats(ui: &SyncUi, state_path: &Path, targets: &[Target]) {
    let state = State::open(state_path);
    let values = state
        .as_ref()
        .ok()
        .and_then(|state| state.stats_for_targets(targets).ok());
    match values {
        Some((count, size, last)) => {
            ui.files.set_text(&count.to_string());
            ui.size
                .set_text(&crate::jobs::format_bytes(size.max(0) as f64));
            ui.last_transfer.set_text(&if last.is_some() {
                fmt_rel(last)
            } else {
                "Noch nie".into()
            });
        }
        None => {
            ui.files.set_text("—");
            ui.size.set_text("—");
            ui.last_transfer.set_text("—");
        }
    }
    ui.last_success.set_visible(!targets.is_empty());
    let text = match state.and_then(|state| state.last_successful_sync(targets)) {
        Ok(Some(time)) => format!("Letzte erfolgreiche Sicherung {}", fmt_rel(Some(time))),
        Ok(None) => "Noch keine bestätigte Sicherung".into(),
        Err(_) => "Sicherungsstatus konnte nicht gelesen werden".into(),
    };
    if ui.last_success.text().as_str() != text {
        ui.last_success.set_text(&text);
    }
}

fn set_status(ui: &SyncUi, status: &str) {
    for class in ["success", "busy", "error"] {
        ui.banner.remove_css_class(class);
    }
    ui.banner.add_css_class(status);
    let glyph = match status {
        "success" => "object-select-symbolic",
        "error" => "dialog-warning-symbolic",
        "busy" => "emblem-synchronizing-symbolic",
        _ => "folder-documents-symbolic",
    };
    ui.symbol.set_icon_name(Some(glyph));
    let busy = status == "busy";
    ui.sub.set_wrap(!busy);
    ui.sub.set_single_line_mode(busy);
    ui.sub.set_ellipsize(if busy {
        gtk::pango::EllipsizeMode::Middle
    } else {
        gtk::pango::EllipsizeMode::None
    });
    ui.sub.set_tooltip_text(None);
    ui.progress.set_visible(busy);
    ui.controls.set_visible(busy);
    ui.errors.set_visible(false);
    ui.errors.set_expanded(false);
}

fn endpoint_card(
    window: &gtk::Window,
    nav: &adw::NavigationView,
    target: &Target,
    index: usize,
    count: usize,
    config: &Rc<RefCell<Config>>,
    progress: &gtk::ProgressBar,
) -> (gtk::Box, TargetStatus) {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
    card.add_css_class("card");
    card.add_css_class("panel");
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    header.set_margin_bottom(8);
    let heading = gtk::Label::new(Some(&if count == 1 {
        "Ziel".into()
    } else {
        format!("Ziel {}", index + 1)
    }));
    heading.add_css_class("title-4");
    heading.set_xalign(0.0);
    heading.set_hexpand(true);
    header.append(&heading);
    let label = format!("{} entfernen", cloudsave_core::target_label(target));
    let remove = remove_button(&label);
    remove.set_tooltip_text(Some("Endpunkt entfernen · verfügbar zwischen Aufträgen"));
    progress
        .bind_property("visible", &remove, "sensitive")
        .invert_boolean()
        .sync_create()
        .build();
    {
        let window = window.downgrade();
        let nav = nav.downgrade();
        let config = config.clone();
        let target = target.clone();
        let progress = progress.downgrade();
        remove.connect_clicked(move |_| {
            if let (Some(window), Some(nav), Some(progress)) =
                (window.upgrade(), nav.upgrade(), progress.upgrade())
            {
                confirm_target_removal(&window, &nav, &config, &target, &progress);
            }
        });
    }
    header.append(&remove);
    card.append(&header);
    card.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    let (name, description) = match target {
        Target::Local { path } => ("Lokaler Ordner", path.to_string_lossy().to_string()),
        Target::Webdav { url, user } => (
            if glib::Uri::parse(url, glib::UriFlags::NONE)
                .ok()
                .and_then(|uri| uri.host())
                .is_some_and(|host| host.ends_with(".your-storagebox.de"))
            {
                "Hetzner Storage Box"
            } else {
                "WebDAV"
            },
            format!("{} · Benutzer {}", url, user),
        ),
    };
    let details = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    details.add_css_class("target-details");
    details.append(&symbolic_icon(
        if matches!(target, Target::Local { .. }) {
            "drive-harddisk-symbolic"
        } else {
            "network-server-symbolic"
        },
        24,
    ));
    let text = gtk::Box::new(gtk::Orientation::Vertical, 4);
    text.set_hexpand(true);
    let title = gtk::Label::new(Some(name));
    title.add_css_class("heading");
    title.set_xalign(0.0);
    title.set_wrap(true);
    text.append(&title);
    let subtitle = gtk::Label::new(Some(&description));
    subtitle.add_css_class("caption");
    subtitle.add_css_class("supporting-text");
    subtitle.set_xalign(0.0);
    subtitle.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    subtitle.set_width_chars(10);
    subtitle.set_max_width_chars(30);
    subtitle.set_tooltip_text(Some(&description));
    text.append(&subtitle);
    let summary = gtk::Label::new(Some("Noch nicht geprüft"));
    summary.add_css_class("caption");
    summary.set_wrap(true);
    summary.set_xalign(0.0);
    text.append(&summary);
    details.append(&text);
    card.append(&details);
    let (result_details, error_text) = error_details();
    card.append(&result_details);

    let actions = adw::WrapBox::new();
    actions.set_child_spacing(8);
    actions.set_line_spacing(8);
    card.append(&actions);
    let test = gtk::Button::with_label("Verbindung testen");
    actions.append(&test);
    let status = gtk::Label::new(None);
    status.set_wrap(true);
    status.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    status.set_selectable(true);
    status.set_xalign(0.0);
    status.set_margin_top(10);
    status.set_visible(false);
    card.append(&status);
    {
        let target = target.clone();
        test.connect_clicked(move |button| {
            button.set_sensitive(false);
            status.set_visible(true);
            status.remove_css_class("error");
            status.set_text("Verbindung wird geprüft …");
            let target = target.clone();
            let label = cloudsave_core::target_label(&target);
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let result = cloudsave_core::backend_for(&target)
                    .and_then(|backend| backend.test_connection().map_err(Into::into));
                let _ = tx.send(result);
            });
            let status = status.clone();
            let button = button.clone();
            glib::timeout_add_local(Duration::from_millis(150), move || {
                let result = match rx.try_recv() {
                    Ok(result) => result,
                    Err(mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
                    Err(mpsc::TryRecvError::Disconnected) => Err(cloudsave_core::Error(
                        "Verbindungsprüfung abgebrochen. Bitte erneut versuchen.".into(),
                    )),
                };
                button.set_sensitive(true);
                match result {
                    Ok(()) => status.set_text(&format!("{label} ✓")),
                    Err(error) => {
                        status.add_css_class("error");
                        status.set_text(&format!("{label}: {error}"));
                    }
                }
                glib::ControlFlow::Break
            });
        });
    }

    let restore = crate::wrapping_button("Sicherungen wiederherstellen");
    actions.append(&restore);
    {
        let window = window.clone();
        let nav = nav.clone();
        let target = target.clone();
        restore.connect_clicked(move |_| {
            nav.push(&crate::restore::page(
                &window,
                std::slice::from_ref(&target),
            ));
        });
    }
    (
        card,
        TargetStatus {
            summary,
            details: result_details,
            error_text,
        },
    )
}

fn remove_button(label: &str) -> gtk::Button {
    let remove = gtk::Button::from_icon_name("list-remove-symbolic");
    remove.add_css_class("flat");
    remove.add_css_class("folder-remove");
    remove.set_valign(gtk::Align::Center);
    remove.set_tooltip_text(Some(label));
    remove.update_property(&[gtk::accessible::Property::Label(label)]);
    remove
}

// Keep long folder names and endpoint paths readable at narrow widths.
// Let the heading wrap like the body instead of measuring it as one line.
fn removal_dialog(title: &str, message: &str, targets: &str) -> adw::AlertDialog {
    let dialog = adw::AlertDialog::new(None, None);
    dialog.set_title(title);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    for text in [title, message, targets] {
        let label = gtk::Label::new(Some(text));
        label.set_wrap(true);
        label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        label.set_justify(gtk::Justification::Center);
        if text == title {
            label.add_css_class("title-2");
        }
        content.append(&label);
    }
    dialog.set_extra_child(Some(&content));
    dialog
}

fn confirm_target_removal(
    window: &gtk::Window,
    nav: &adw::NavigationView,
    config: &Rc<RefCell<Config>>,
    target: &Target,
    progress: &gtk::ProgressBar,
) {
    let dialog = removal_dialog(
        "Endpunkt entfernen?",
        "Cloudsave beendet die Sicherung an diesem Ziel. Vorhandene Sicherungen am Ziel bleiben erhalten.",
        &cloudsave_core::target_label(target),
    );
    dialog.add_responses(&[("cancel", "Abbrechen"), ("remove", "Endpunkt entfernen")]);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
    let window_ref = window.downgrade();
    let nav = nav.downgrade();
    let config = config.clone();
    let target = target.clone();
    let progress = progress.downgrade();
    dialog.connect_response(Some("remove"), move |_, _| {
        let (Some(window), Some(nav), Some(progress)) =
            (window_ref.upgrade(), nav.upgrade(), progress.upgrade())
        else {
            return;
        };
        let message = if progress.is_visible() || crate::jobs::snapshot().active.is_some() {
            "Ein Auftrag läuft. Entferne den Endpunkt, sobald er beendet ist.".into()
        } else {
            let mut updated = config.borrow().clone();
            updated.remove_target(&target);
            match updated.save(&Config::default_path()) {
                Ok(()) => {
                    *config.borrow_mut() = updated.clone();
                    crate::jobs::target_removed(&target);
                    crate::onboarding::show_dashboard(&window, &nav, &updated, false);
                    return;
                }
                Err(error) => error.to_string(),
            }
        };
        let failure = adw::AlertDialog::new(
            Some("Endpunkt konnte nicht entfernt werden"),
            Some(&message),
        );
        failure.add_response("close", "OK");
        failure.present(Some(&window));
    });
    dialog.present(Some(window));
}

pub fn build(
    window: &gtk::Window,
    nav: &adw::NavigationView,
    config: &Config,
    autostart: bool,
) -> gtk::Widget {
    crate::jobs::set_auto_sync(config.settings.auto_sync);
    let state_path = Config::default_state_path();
    let mut config = config.clone();
    if let Err(error) = config
        .initialize_disabled_folders(&state_path)
        .and_then(|changed| {
            if changed {
                config.save(&Config::default_path())
            } else {
                Ok(())
            }
        })
    {
        eprintln!("Gesicherte Ordner konnten nicht übernommen werden. {error}");
    }
    let config = Rc::new(RefCell::new(config));

    let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
    page.add_css_class("dashboard");
    page.set_spacing(16);

    let banner = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    banner.add_css_class("card");
    banner.add_css_class("status-banner");
    let summary = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    summary.set_hexpand(true);
    summary.set_valign(gtk::Align::Center);
    let status_symbol = symbolic_icon("folder-documents-symbolic", 24);
    status_symbol.set_valign(gtk::Align::Start);
    status_symbol.add_css_class("status-symbol");
    summary.append(&status_symbol);
    let status_text = gtk::Box::new(gtk::Orientation::Vertical, 5);
    status_text.set_hexpand(true);
    summary.append(&status_text);
    banner.append(&summary);
    let sync_btn = gtk::Button::with_label("Jetzt synchronisieren");
    sync_btn.set_tooltip_text(Some("Prüft auch den Inhalt vorhandener Kopien. Für WebDAV werden diese Dateien heruntergeladen."));
    sync_btn.add_css_class("suggested-action");
    sync_btn.add_css_class("primary-action");
    let actions = adw::WrapBox::new();
    actions.set_child_spacing(8);
    actions.set_line_spacing(8);
    actions.set_justify(adw::JustifyMode::Fill);
    actions.set_justify_last_line(true);
    actions.set_valign(gtk::Align::Center);
    actions.append(&sync_btn);
    let add_folder = gtk::Button::with_label("Ordner hinzufügen");
    add_folder.add_css_class("suggested-action");
    add_folder.add_css_class("primary-action");
    add_folder.set_visible(false);
    actions.append(&add_folder);
    let add_target = gtk::Button::with_label("Endpunkt hinzufügen");
    add_target.add_css_class("suggested-action");
    add_target.add_css_class("primary-action");
    add_target.set_visible(config.borrow().targets.is_empty());
    actions.append(&add_target);
    let restore = gtk::Button::with_label("Wiederherstellen");
    restore.set_visible(!config.borrow().targets.is_empty());
    {
        let window = window.downgrade();
        let nav = nav.downgrade();
        let config = config.clone();
        restore.connect_clicked(move |_| {
            if let (Some(window), Some(nav)) = (window.upgrade(), nav.upgrade()) {
                nav.push(&crate::restore::page(&window, &config.borrow().targets));
            }
        });
    }
    actions.append(&restore);
    banner.append(&actions);
    page.append(&banner);

    let status_title = gtk::Label::new(Some("Bereit"));
    status_title.add_css_class("title-2");
    status_title.set_halign(gtk::Align::Start);
    status_title.set_xalign(0.0);
    status_title.set_wrap(true);
    status_text.append(&status_title);

    let status_sub = gtk::Label::new(Some("Noch kein Sync durchgeführt"));
    status_sub.add_css_class("supporting-text");
    status_sub.set_xalign(0.0);
    status_sub.set_wrap(true);
    status_sub.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    status_sub.set_selectable(true);
    status_text.append(&status_sub);
    let last_success = gtk::Label::new(None);
    last_success.set_xalign(0.0);
    last_success.set_wrap(true);
    last_success.add_css_class("supporting-text");
    status_text.append(&last_success);
    let (errors, error_text) = error_details();
    status_text.append(&errors);

    let progress = gtk::ProgressBar::new();
    progress.set_fraction(0.0);
    progress.set_show_text(true);
    progress.set_text(Some("Abgleich läuft …"));
    progress.set_hexpand(true);
    progress.set_visible(false);
    status_text.append(&progress);

    let controls = adw::WrapBox::new();
    controls.set_child_spacing(6);
    controls.set_line_spacing(6);
    controls.set_visible(false);
    let pause = gtk::Button::with_label("Pausieren");
    pause.set_tooltip_text(Some("Nach der laufenden Datei pausieren"));
    let cancel = gtk::Button::with_label("Abbrechen");
    controls.append(&pause);
    controls.append(&cancel);
    status_text.append(&controls);
    let control = Rc::new(RefCell::new(None::<TransferControl>));
    let pause_control = control.clone();
    pause.connect_clicked(move |_| {
        if let Some(control) = pause_control.borrow().as_ref() {
            control.toggle_pause();
        }
    });
    let cancel_control = control.clone();
    cancel.connect_clicked(move |_| {
        if let Some(control) = cancel_control.borrow().as_ref() {
            control.cancel();
        }
    });

    let auto_status = gtk::Label::new(None);
    auto_status.set_wrap(true);
    auto_status.set_xalign(0.0);
    auto_status.add_css_class("caption");
    auto_status.add_css_class("supporting-text");
    let (watch_details, watch_error_text) = error_details();

    let cols = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    cols.set_homogeneous(true);
    cols.set_hexpand(true);

    page.append(&cols);

    let left_column = gtk::Box::new(gtk::Orientation::Vertical, 16);
    left_column.set_valign(gtk::Align::Start);
    cols.append(&left_column);
    let left = gtk::Box::new(gtk::Orientation::Vertical, 0);
    left.add_css_class("card");
    left.add_css_class("panel");
    left_column.append(&left);

    let section = gtk::Label::new(Some("Gesicherte Ordner"));
    section.add_css_class("title-4");
    section.set_halign(gtk::Align::Start);
    section.set_height_request(34);
    section.set_margin_bottom(6);
    left.append(&section);

    let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let folder_notice = gtk::Label::new(None);
    folder_notice.set_wrap(true);
    folder_notice.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    folder_notice.set_xalign(0.0);
    folder_notice.set_visible(false);
    let removal_requested = Rc::new(Cell::new(false));
    let folders = FolderList {
        list: list.downgrade(),
        window: window.downgrade(),
        config: config.clone(),
        notice: folder_notice.downgrade(),
        removal_requested: removal_requested.clone(),
        rows: Rc::new(RefCell::new(BTreeMap::new())),
    };
    for folder in &config.borrow().folders {
        folders.append(&list, folder);
    }
    if let Some(disabled) = &config.borrow().settings.disabled_folders {
        for folder in disabled
            .iter()
            .filter(|path| !config.borrow().folders.contains(path))
        {
            folders.append(&list, folder);
        }
    }
    left.append(&list);
    left.append(&folder_notice);

    let add_btn = gtk::Button::with_label("Ordner hinzufügen");
    add_btn.set_halign(gtk::Align::Start);
    add_btn.set_margin_top(14);
    {
        let window = window.clone();
        let list = list.clone();
        add_btn.connect_clicked(move |_| {
            let dialog = gtk::FileDialog::new();
            let window_arg = window.clone();
            let folders = folders.clone();
            let list = list.clone();
            dialog.select_folder(
                Some(&window_arg),
                None::<&gtk::gio::Cancellable>,
                move |res| {
                    if let Ok(file) = res {
                        if let Some(path) = file.path() {
                            folders.add(&list, path);
                        }
                    }
                },
            );
        });
    }
    left.append(&add_btn);
    add_folder
        .bind_property("visible", &add_btn, "visible")
        .invert_boolean()
        .sync_create()
        .build();
    let folder_picker = add_btn.downgrade();
    add_folder.connect_clicked(move |_| {
        if let Some(button) = folder_picker.upgrade() {
            button.emit_clicked();
        }
    });

    let settings_card = gtk::Box::new(gtk::Orientation::Vertical, 0);
    settings_card.add_css_class("card");
    let expander_btn = gtk::Button::new();
    expander_btn.add_css_class("flat");
    expander_btn.add_css_class("expander-btn");
    let exp_hbox = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let exp_label = gtk::Label::new(Some("Einstellungen"));
    exp_label.add_css_class("heading");
    exp_label.set_halign(gtk::Align::Start);
    exp_label.set_hexpand(true);
    let arrow = gtk::Image::from_icon_name("pan-down-symbolic");
    arrow.set_pixel_size(14);
    arrow.set_valign(gtk::Align::Center);
    exp_hbox.append(&exp_label);
    exp_hbox.append(&arrow);
    expander_btn.set_child(Some(&exp_hbox));
    settings_card.append(&expander_btn);

    let revealer = gtk::Revealer::new();
    revealer.set_transition_type(gtk::RevealerTransitionType::SlideDown);
    let settings_body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    settings_body.add_css_class("settings-body");
    let body_sep = gtk::Separator::new(gtk::Orientation::Horizontal);
    settings_body.append(&body_sep);

    let interval_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    interval_row.add_css_class("folder-row");
    let interval_label = gtk::Label::new(Some("Zusätzlicher Kontrollscan (Minuten)"));
    interval_label.set_halign(gtk::Align::Start);
    interval_label.set_xalign(0.0);
    interval_label.set_wrap(true);
    interval_label.set_hexpand(true);
    let interval_adj = gtk::Adjustment::new(
        config.borrow().settings.sync_interval_minutes as f64,
        1.0,
        120.0,
        1.0,
        10.0,
        0.0,
    );
    let interval_spin = gtk::SpinButton::new(Some(&interval_adj), 1.0, 0);
    interval_spin.set_valign(gtk::Align::Center);
    {
        let config = config.clone();
        interval_spin.connect_value_changed(move |s| {
            let mut cfg = config.borrow_mut();
            cfg.settings.sync_interval_minutes = s.value().max(1.0) as u64;
            let _ = cfg.save(&Config::default_path());
        });
    }
    interval_row.append(&interval_label);
    interval_spin.update_property(&[gtk::accessible::Property::Label(
        "Kontrollscan-Intervall in Minuten",
    )]);
    interval_row.append(&interval_spin);
    settings_body.append(&interval_row);
    let live_hint = gtk::Label::new(Some("Live-Sync überträgt Änderungen nach etwa 3 Sekunden Ruhezeit. Der Kontrollscan findet verpasste Änderungen. „Jetzt synchronisieren“ prüft zusätzlich die Inhalte vorhandener Kopien und repariert Abweichungen. Bei WebDAV werden die geprüften Dateien dafür heruntergeladen."));
    live_hint.set_wrap(true);
    live_hint.set_xalign(0.0);
    live_hint.add_css_class("supporting-text");
    settings_body.append(&live_hint);

    settings_body.append(&crate::exclusion_picker::build(window, config.clone()));

    let mode_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    mode_box.add_css_class("folder-row");
    let mode_label = gtk::Label::new(Some("Sicherungsmodus"));
    mode_label.set_xalign(0.0);
    mode_label.add_css_class("heading");
    mode_box.append(&mode_label);
    let mode =
        gtk::DropDown::from_strings(&["Backup (keine Löschungen)", "Spiegelung (mit Löschungen)"]);
    mode.set_selected(if config.borrow().settings.sync_mode == SyncMode::Backup {
        0
    } else {
        1
    });
    mode_box.append(&mode);
    let mode_hint = gtk::Label::new(Some(
        "Bei Spiegelung werden lokal gelöschte Dateien auch aus den Sicherungen entfernt.",
    ));
    mode_hint.set_wrap(true);
    mode_hint.set_xalign(0.0);
    mode_hint.add_css_class("supporting-text");
    mode_box.append(&mode_hint);
    {
        let config = config.clone();
        let reverting = Rc::new(std::cell::Cell::new(false));
        mode.connect_selected_notify(move |dropdown| {
            if reverting.get() { return; }
            let mut next = config.borrow().clone();
            next.settings.sync_mode = if dropdown.selected() == 0 { SyncMode::Backup } else { SyncMode::Mirror };
            match next.save(&Config::default_path()) {
                Ok(()) => { *config.borrow_mut() = next; mode_hint.set_text("Bei Spiegelung werden lokal gelöschte Dateien auch aus den Sicherungen entfernt."); }
                Err(error) => {
                    mode_hint.set_text(&format!("Modus nicht gespeichert: {error}"));
                    reverting.set(true);
                    dropdown.set_selected(if config.borrow().settings.sync_mode == SyncMode::Backup { 0 } else { 1 });
                    reverting.set(false);
                }
            }
        });
    }
    settings_body.append(&mode_box);

    {
        let autostart = config.borrow().settings.autostart;
        let config = config.clone();
        switch_row(
            &settings_body,
            "Beim Systemstart automatisch starten",
            autostart,
            move |on| {
                {
                    let mut cfg = config.borrow_mut();
                    cfg.settings.autostart = on;
                    let _ = cfg.save(&Config::default_path());
                }
                let _ = cloudsave_core::set_autostart(on);
            },
        );
    }
    {
        let run_bg = config.borrow().settings.run_in_background;
        let config = config.clone();
        switch_row(
            &settings_body,
            "Beim Schließen im Hintergrund weiterlaufen",
            run_bg,
            move |on| {
                let mut cfg = config.borrow_mut();
                cfg.settings.run_in_background = on;
                let _ = cfg.save(&Config::default_path());
            },
        );
    }

    let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
    settings_body.append(&sep);
    let quit_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    quit_row.add_css_class("folder-row");
    let quit_label = gtk::Label::new(Some("Beenden"));
    quit_label.set_halign(gtk::Align::Start);
    quit_label.set_hexpand(true);
    let quit_btn = gtk::Button::with_label("App beenden");
    quit_btn.set_valign(gtk::Align::Center);
    {
        let window = window.clone();
        quit_btn.connect_clicked(move |_| {
            if let Some(app) = window.application() {
                app.quit();
            }
        });
    }
    quit_row.append(&quit_label);
    quit_row.append(&quit_btn);
    settings_body.append(&quit_row);

    revealer.set_child(Some(&settings_body));
    settings_card.append(&revealer);
    let rev = revealer.clone();
    let arr = arrow.clone();
    expander_btn.connect_clicked(move |_| {
        let revealed = rev.reveals_child();
        rev.set_reveal_child(!revealed);
        arr.set_icon_name(Some(if revealed {
            "pan-down-symbolic"
        } else {
            "pan-up-symbolic"
        }));
    });

    let right = gtk::Box::new(gtk::Orientation::Vertical, 16);
    right.set_valign(gtk::Align::Start);
    cols.append(&right);
    let targets = config.borrow().targets.clone();
    if targets.is_empty() {
        let empty = gtk::Box::new(gtk::Orientation::Vertical, 8);
        empty.add_css_class("card");
        empty.add_css_class("panel");
        let title = gtk::Label::new(Some("Kein Endpunkt konfiguriert"));
        title.add_css_class("heading");
        title.set_xalign(0.0);
        title.set_wrap(true);
        empty.append(&title);
        right.append(&empty);
    }
    let target_statuses = targets
        .iter()
        .enumerate()
        .map(|(index, target)| {
            let (card, status) = endpoint_card(
                window,
                nav,
                target,
                index,
                targets.len(),
                &config,
                &progress,
            );
            right.append(&card);
            status
        })
        .collect();

    let add_target_btn = crate::wrapping_button("Weiteren Endpunkt hinzufügen");
    add_target_btn.set_halign(gtk::Align::Start);
    progress
        .bind_property("visible", &add_target_btn, "sensitive")
        .invert_boolean()
        .sync_create()
        .build();
    {
        let window = window.clone();
        let nav = nav.clone();
        let config = config.clone();
        add_target_btn.connect_clicked(move |_| {
            nav.push(&crate::onboarding::add_target_page(
                &window,
                &nav,
                config.clone(),
            ));
        });
    }
    right.append(&add_target_btn);
    add_target_btn.set_visible(!targets.is_empty());
    let target_picker = add_target_btn.downgrade();
    add_target.connect_clicked(move |_| {
        if let Some(button) = target_picker.upgrade() {
            button.emit_clicked();
        }
    });

    let automatic = gtk::Box::new(gtk::Orientation::Vertical, 6);
    automatic.add_css_class("card");
    automatic.add_css_class("sync-controls");
    let auto_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let auto_text = gtk::Box::new(gtk::Orientation::Vertical, 3);
    auto_text.set_hexpand(true);
    let auto_label = gtk::Label::new(Some("Automatisch synchronisieren"));
    auto_label.add_css_class("heading");
    auto_label.set_xalign(0.0);
    auto_label.set_wrap(true);
    auto_text.append(&auto_label);
    let scope = gtk::Label::new(Some("Für alle Endpunkte"));
    scope.add_css_class("caption");
    scope.add_css_class("supporting-text");
    scope.set_xalign(0.0);
    auto_text.append(&scope);
    let auto_switch = gtk::Switch::new();
    auto_switch.set_active(config.borrow().settings.auto_sync);
    auto_switch.set_valign(gtk::Align::Center);
    auto_switch.update_property(&[gtk::accessible::Property::Label(
        "Automatisch synchronisieren – für alle Endpunkte",
    )]);
    {
        let config = config.clone();
        auto_switch.connect_active_notify(move |switch| {
            crate::jobs::set_auto_sync(switch.is_active());
            config.borrow_mut().settings.auto_sync = switch.is_active();
            let _ = config.borrow().save(&Config::default_path());
        });
    }
    auto_row.append(&auto_text);
    auto_row.append(&auto_switch);
    automatic.append(&auto_row);
    automatic.append(&auto_status);
    automatic.append(&watch_details);
    left_column.append(&automatic);

    let stats = gtk::Expander::new(Some("Sicherungsdetails"));
    stats.add_css_class("card");
    stats.add_css_class("stats");
    let stats_rows = gtk::Box::new(gtk::Orientation::Vertical, 10);
    stats_rows.set_margin_top(12);
    let (files_row, files_value) = stat_row("text-x-generic-symbolic", "Erfasste Dateikopien");
    let (size_row, size_value) = stat_row("drive-harddisk-symbolic", "Erfasste Sicherungsgröße");
    let (time_row, time_value) = stat_row("document-open-recent-symbolic", "Letzte Übertragung");
    stats_rows.append(&files_row);
    stats_rows.append(&size_row);
    stats_rows.append(&time_row);
    stats.set_child(Some(&stats_rows));
    page.append(&stats);
    page.append(&settings_card);

    let ui = SyncUi {
        title: status_title.clone(),
        sub: status_sub.clone(),
        progress: progress.clone(),
        controls,
        pause,
        control,
        btn: sync_btn.clone(),
        banner: banner.clone(),
        symbol: status_symbol.clone(),
        files: files_value,
        size: size_value,
        last_transfer: time_value,
        last_success,
        add_folder,
        targets: target_statuses,
        errors,
        error_text,
    };
    show_idle_config(&config.borrow(), &ui);
    update_stats(&ui, &state_path, &targets);
    {
        let config = config.clone();
        let ui = ui.clone();
        let state_path = state_path.clone();
        sync_btn.connect_clicked(move |_| {
            trigger_sync(&config, &ui, &state_path, SyncCheck::Full);
        });
    }

    let scrolled = gtk::ScrolledWindow::new();
    scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    let responsive = adw::BreakpointBin::new();
    responsive.set_size_request(350, 360);
    let clamp = adw::Clamp::builder()
        .maximum_size(1120)
        .tightening_threshold(960)
        .child(&page)
        .build();
    scrolled.set_child(Some(&clamp));
    responsive.set_child(Some(&scrolled));
    let narrow = adw::Breakpoint::new(
        adw::BreakpointCondition::parse("max-width: 800sp").expect("valid layout breakpoint"),
    );
    let vertical = gtk::Orientation::Vertical.to_value();
    narrow.add_setter(&cols, "orientation", Some(&vertical));
    narrow.add_setter(&cols, "homogeneous", Some(&false.to_value()));
    narrow.add_setter(&banner, "orientation", Some(&vertical));
    responsive.add_breakpoint(narrow);
    scrolled.set_vexpand(true);

    if autostart {
        trigger_sync(&config, &ui, &state_path, SyncCheck::Changes);
    }

    {
        let config = config.clone();
        let ui = ui.clone();
        let state_path = state_path.clone();
        let mut watch_config = WatchConfig::for_config(&config.borrow(), &state_path);
        let watcher = ChangeWatcher::new(watch_config.clone());
        let mut pending: Option<Instant> = None;
        let mut watch_ready = false;
        let mut watch_error: Option<String> = None;
        let mut last = Instant::now();
        let mut was_syncing = ui.control.borrow().is_some();
        let mut stats_updated = Instant::now();
        let mut has_work = config.borrow().has_sync_work();
        let owner = page.downgrade();
        glib::timeout_add_local(Duration::from_millis(500), move || {
            if owner.upgrade().is_none() {
                return glib::ControlFlow::Break;
            }
            if stats_updated.elapsed() >= Duration::from_secs(30) {
                update_stats(&ui, &state_path, &config.borrow().targets);
                stats_updated = Instant::now();
            }
            let cfg = config.borrow();
            let syncing = ui.control.borrow().is_some();
            if was_syncing && !syncing {
                last = Instant::now();
            }
            was_syncing = syncing;
            if !syncing && has_work != cfg.has_sync_work() {
                has_work = cfg.has_sync_work();
                show_idle_config(&cfg, &ui);
            }
            let next_watch_config = WatchConfig::for_config(&cfg, &state_path);
            if next_watch_config != watch_config {
                watch_config = next_watch_config;
                watcher.update(watch_config.clone());
                pending = None;
                watch_ready = false;
                watch_error = None;
            }
            while let Ok(event) = watcher.try_recv() {
                match event {
                    WatchEvent::Changed if cfg.settings.auto_sync => pending = Some(Instant::now()),
                    WatchEvent::Ready => {
                        watch_ready = true;
                        watch_error = None;
                    }
                    WatchEvent::Unavailable(error) => {
                        watch_ready = false;
                        watch_error = Some(error);
                    }
                    _ => {}
                }
            }
            let message = if !cfg.settings.auto_sync {
                "Live-Sync pausiert. Manuelles Synchronisieren ist weiterhin möglich.".to_string()
            } else if watch_error.is_some() {
                "Live-Sync eingeschränkt. Der Kontrollscan bleibt aktiv.".into()
            } else if watch_ready {
                "Live-Sync aktiv · Übertragung nach etwa 3 Sekunden Ruhezeit.".to_string()
            } else {
                "Live-Sync wird vorbereitet …".to_string()
            };
            if auto_status.text().as_str() != message {
                auto_status.set_text(&message);
            }
            let detail = watch_error
                .as_deref()
                .filter(|_| cfg.settings.auto_sync)
                .unwrap_or_default();
            if watch_error_text.text().as_str() != detail {
                watch_error_text.set_text(detail);
                watch_details.set_visible(!detail.is_empty());
            }
            if !cfg.settings.auto_sync {
                pending = None;
                return glib::ControlFlow::Continue;
            }
            let due = pending.is_some_and(|time| time.elapsed() >= Duration::from_secs(3));
            let fallback_due = last.elapsed()
                >= Duration::from_secs(
                    cfg.settings.sync_interval_minutes.max(1).saturating_mul(60),
                );
            drop(cfg);
            if !syncing && ui.btn.is_sensitive() && (due || fallback_due || removal_requested.get())
            {
                removal_requested.set(false);
                if fallback_due {
                    watcher.update(watch_config.clone());
                }
                pending = None;
                trigger_sync(&config, &ui, &state_path, SyncCheck::Changes);
                was_syncing = ui.control.borrow().is_some();
                if !was_syncing {
                    last = Instant::now();
                }
            }
            glib::ControlFlow::Continue
        });
    }

    responsive.upcast()
}

fn switch_row(body: &gtk::Box, name: &str, active: bool, on_toggle: impl Fn(bool) + 'static) {
    let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
    body.append(&sep);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.add_css_class("folder-row");
    let label = gtk::Label::new(Some(name));
    label.set_halign(gtk::Align::Start);
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_hexpand(true);
    let sw = gtk::Switch::new();
    sw.update_property(&[gtk::accessible::Property::Label(name)]);
    sw.set_active(active);
    sw.connect_active_notify(move |s| on_toggle(s.is_active()));
    row.append(&label);
    row.append(&sw);
    body.append(&row);
}

#[derive(Clone)]
struct FolderList {
    list: glib::WeakRef<gtk::Box>,
    window: glib::WeakRef<gtk::Window>,
    config: Rc<RefCell<Config>>,
    notice: glib::WeakRef<gtk::Label>,
    removal_requested: Rc<Cell<bool>>,
    rows: Rc<RefCell<BTreeMap<PathBuf, glib::WeakRef<gtk::CheckButton>>>>,
}

impl FolderList {
    fn notice(&self, text: Option<&str>) {
        if let Some(label) = self.notice.upgrade() {
            label.set_text(text.unwrap_or_default());
            label.set_visible(text.is_some());
        }
    }

    fn save(&self, updated: Config) -> bool {
        match updated.save(&Config::default_path()) {
            Ok(()) => {
                *self.config.borrow_mut() = updated;
                self.notice(None);
                true
            }
            Err(error) => {
                self.notice(Some(&format!(
                    "Änderung konnte nicht gespeichert werden. {error}"
                )));
                false
            }
        }
    }

    fn can_add(&self, path: &Path) -> bool {
        match self.config.borrow().folder_removal_pending(path) {
            Ok(false) => true,
            Ok(true) => {
                self.notice(Some(
                    "Für diesen Sicherungsordner steht noch eine Entfernung aus.",
                ));
                false
            }
            Err(error) => {
                self.notice(Some(&error.to_string()));
                false
            }
        }
    }

    fn add(&self, list: &gtk::Box, path: PathBuf) {
        if let Some(check) = self
            .rows
            .borrow()
            .get(&path)
            .and_then(glib::WeakRef::upgrade)
        {
            check.set_active(true);
        } else if self.can_add(&path) {
            let mut updated = self.config.borrow().clone();
            updated.set_folder_enabled(&path, true);
            if self.save(updated) {
                self.append(list, &path);
            }
        }
    }

    fn remove(&self, row: &gtk::Box, path: &Path) {
        let Some(list) = self.list.upgrade() else {
            return;
        };
        let mut updated = self.config.borrow().clone();
        if let Err(error) = updated.remove_folder(path) {
            self.notice(Some(&error.to_string()));
            return;
        }
        let queued = updated.settings.pending_folder_removals.len()
            > self.config.borrow().settings.pending_folder_removals.len();
        if !self.save(updated) {
            return;
        }
        if let Some(divider) = row.prev_sibling().or_else(|| row.next_sibling()) {
            list.remove(&divider);
        }
        list.remove(row);
        self.rows.borrow_mut().remove(path);
        if queued {
            self.removal_requested.set(true);
        }
    }

    fn append(&self, list: &gtk::Box, path: &Path) {
        if list.first_child().is_some() {
            let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
            list.append(&sep);
        }
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row.add_css_class("folder-row");
        let check = gtk::CheckButton::new();
        check.set_active(
            self.config
                .borrow()
                .folders
                .iter()
                .any(|folder| folder == path),
        );
        row.append(&check);
        row.append(&symbolic_icon("folder-symbolic", 20));
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| path.to_string_lossy().to_string());
        let label = gtk::Label::new(Some(&name));
        label.add_css_class("heading");
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.set_width_chars(8);
        label.set_max_width_chars(40);
        label.set_tooltip_text(Some(&name));
        check.update_property(&[gtk::accessible::Property::Label(&format!("{name} sichern"))]);
        let text = gtk::Box::new(gtk::Orientation::Vertical, 3);
        text.set_hexpand(true);
        text.append(&label);
        let path_text = path.to_string_lossy();
        let location = gtk::Label::new(Some(&path_text));
        location.add_css_class("caption");
        location.add_css_class("supporting-text");
        location.set_xalign(0.0);
        location.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        location.set_width_chars(8);
        location.set_max_width_chars(45);
        location.set_tooltip_text(Some(&path_text));
        text.append(&location);
        row.append(&text);

        let remove_label = format!("{name} entfernen");
        let remove = remove_button(&remove_label);
        row.append(&remove);

        self.rows
            .borrow_mut()
            .insert(path.to_path_buf(), check.downgrade());
        let folders = self.clone();
        let source = path.to_path_buf();
        check.connect_toggled(move |check| {
            let mut updated = folders.config.borrow().clone();
            if check.is_active() == updated.folders.contains(&source) {
                return;
            }
            if check.is_active() && !folders.can_add(&source) {
                check.set_active(false);
                return;
            }
            updated.set_folder_enabled(&source, check.is_active());
            if !folders.save(updated) {
                check.set_active(!check.is_active());
            }
        });

        let folders = self.clone();
        let row_ref = row.downgrade();
        let path = path.to_path_buf();
        remove.connect_clicked(move |_| {
            let (Some(window), Some(row)) = (folders.window.upgrade(), row_ref.upgrade()) else { return; };
            let config = folders.config.borrow();
            if !config.settings.auto_sync || config.targets.is_empty() {
                drop(config);
                folders.remove(&row, &path);
                return;
            }

            let targets = config.targets.iter().map(cloudsave_core::target_label).collect::<Vec<_>>().join("\n");
            let message = "Cloudsave entfernt die zugeordneten Sicherungskopien beim nächsten Sync an diesen Endpunkten. Deine lokalen Originaldateien bleiben erhalten.";
            let dialog = removal_dialog(&format!("„{name}“ aus der Sicherung entfernen?"), message, &targets);
            dialog.add_responses(&[("cancel", "Abbrechen"), ("remove", "Ordner und Kopien entfernen")]);
            dialog.set_close_response("cancel");
            dialog.set_default_response(Some("cancel"));
            dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
            let row = row.downgrade();
            let folders = folders.clone();
            let path = path.clone();
            dialog.connect_response(Some("remove"), move |_, _| {
                if let Some(row) = row.upgrade() {
                    folders.remove(&row, &path);
                }
            });
            dialog.present(Some(&window));
        });

        list.append(&row);
    }
}

fn show_idle_config(config: &Config, ui: &SyncUi) {
    set_status(ui, "ready");
    let has_targets = !config.targets.is_empty();
    let has_work = config.has_sync_work();
    ui.add_folder.set_visible(has_targets && !has_work);
    ui.btn.set_visible(has_targets && has_work);
    ui.btn.set_sensitive(has_targets && has_work);
    ui.sub.set_visible(false);
    if !has_targets {
        ui.title.set_text("Endpunkt einrichten");
        ui.sub
            .set_text("Kein Endpunkt konfiguriert. Bitte einen Endpunkt hinzufügen.");
        ui.sub.set_visible(true);
    } else if !has_work {
        ui.title.set_text("Keine Ordner ausgewählt");
    } else {
        ui.title.set_text("Bereit");
    }
}

fn show_target_status(status: &TargetStatus, title: &str, errors: &[String], success: bool) {
    status.summary.set_text(title);
    status.summary.remove_css_class("success");
    status.summary.remove_css_class("error");
    if success {
        status.summary.add_css_class("success");
    } else if !errors.is_empty() {
        status.summary.add_css_class("error");
    }
    status.error_text.set_text(&errors.join("\n"));
    status.details.set_expanded(false);
    status.details.set_visible(!errors.is_empty());
}

fn show_sync_errors(ui: &SyncUi, title: &str, message: &str, errors: &str) {
    set_status(ui, "error");
    ui.title.set_text(title);
    ui.sub.set_text(message);
    ui.sub.set_visible(true);
    ui.error_text.set_text(errors);
    ui.errors.set_visible(!errors.is_empty());
}

fn show_sync_start(ui: &SyncUi, check: SyncCheck) {
    set_status(ui, "busy");
    ui.title.set_text("Sync läuft");
    ui.sub.set_text("Dateien werden abgeglichen …");
    ui.sub.set_visible(true);
    ui.progress.set_fraction(0.0);
    ui.progress.set_text(Some("Abgleich läuft …"));
    ui.pause.set_label("Pausieren");
    ui.controls.set_sensitive(true);
    if check == SyncCheck::Full {
        for status in &ui.targets {
            show_target_status(status, "Wird geprüft …", &[], false);
        }
    }
}

fn trigger_sync(config: &Rc<RefCell<Config>>, ui: &SyncUi, state_path: &Path, check: SyncCheck) {
    let cfg = config.borrow().clone();
    if cfg.targets.is_empty() || !cfg.has_sync_work() {
        show_idle_config(&cfg, ui);
        return;
    }
    ui.btn.set_sensitive(false);
    let mut visible_sync = check == SyncCheck::Full;
    if visible_sync {
        show_sync_start(ui, check);
    }

    let folders = cfg.folders.clone();
    let control = TransferControl::default();
    *ui.control.borrow_mut() = Some(control.clone());
    let state_path_owned = state_path.to_path_buf();
    let (tx, rx) = mpsc::channel::<Result<SyncReport, String>>();
    std::thread::spawn(move || {
        let res =
            crate::jobs::sync(&cfg, &state_path_owned, control, check).map_err(|e| e.to_string());
        let _ = tx.send(res);
    });

    let ui = ui.clone();
    let config = config.clone();
    let state_path = state_path.to_path_buf();
    glib::timeout_add_local(Duration::from_millis(150), move || match rx.try_recv() {
        Ok(Ok(mut report)) => {
            ui.control.borrow_mut().take();
            if !visible_sync
                && report.is_unchanged()
                && !ui.banner.has_css_class("error")
                && config.borrow().folders == folders
            {
                ui.btn.set_sensitive(true);
                return glib::ControlFlow::Break;
            }
            if !report.removed_folders.is_empty() {
                let mut updated = config.borrow().clone();
                updated.finish_folder_removals(&report.removed_folders);
                match updated.save(&Config::default_path()) {
                    Ok(()) => *config.borrow_mut() = updated,
                    Err(error) => report.errors.push(format!(
                        "Ordnerentfernung konnte nicht gespeichert werden. {error}"
                    )),
                }
            }
            let config = config.borrow();
            update_stats(&ui, &state_path, &config.targets);
            let affected = report
                .targets
                .iter()
                .filter(|result| !result.errors.is_empty())
                .count();
            let source_error = report.errors.len()
                > report
                    .targets
                    .iter()
                    .map(|result| result.errors.len())
                    .sum();
            for (status, result) in ui.targets.iter().zip(&report.targets) {
                let (title, success) = if report.cancelled {
                    ("Abgleich abgebrochen", false)
                } else if result.unavailable {
                    let message = match result.target {
                        Target::Local { .. } => "Sicherungsordner nicht verfügbar",
                        Target::Webdav { .. } => "Cloud-Speicher nicht verfügbar",
                    };
                    (message, false)
                } else if !result.errors.is_empty() {
                    ("Sicherung unvollständig", false)
                } else if source_error || config.folders != folders {
                    ("Abgleich unvollständig", false)
                } else if check == SyncCheck::Full {
                    ("Sicherung geprüft", true)
                } else {
                    ("Abgleich abgeschlossen", true)
                };
                show_target_status(status, title, &result.errors, success);
            }
            ui.btn.set_sensitive(true);
            if report.cancelled {
                set_status(&ui, "ready");
                ui.title.set_text("Sync abgebrochen");
                ui.sub
                    .set_text(&format!("{} Dateikopien übertragen", report.uploaded));
            } else if !report.errors.is_empty() {
                let title = match affected {
                    1 => "Ein Ziel braucht Aufmerksamkeit",
                    2.. => "Mehrere Ziele brauchen Aufmerksamkeit",
                    _ => "Sicherung unvollständig",
                };
                let message = match (affected > 0, source_error) {
                    (true, true) => "Prüfe die betroffenen Ziele und Quellordner.",
                    (true, false) => "Prüfe die betroffenen Ziele.",
                    _ => "Prüfe die Fehlerdetails und starte den Abgleich erneut.",
                };
                show_sync_errors(&ui, title, message, &report.errors.join("\n"));
            } else if !config.has_sync_work() || !report.attempted {
                show_idle_config(&config, &ui);
            } else if config.folders != folders {
                show_idle_config(&config, &ui);
                ui.title.set_text("Ordnerauswahl geändert");
            } else {
                set_status(&ui, "success");
                ui.title.set_text("Alles synchronisiert");
                ui.sub.set_visible(false);
                ui.progress.set_fraction(1.0);
            }
            glib::ControlFlow::Break
        }
        Ok(Err(e)) => {
            ui.control.borrow_mut().take();
            update_stats(&ui, &state_path, &config.borrow().targets);
            show_sync_errors(
                &ui,
                "Sync fehlgeschlagen",
                "Starte den Abgleich erneut.",
                &e,
            );
            for status in &ui.targets {
                show_target_status(status, "Abgleich unvollständig", &[], false);
            }
            ui.btn.set_sensitive(true);
            glib::ControlFlow::Break
        }
        Err(mpsc::TryRecvError::Empty) => {
            if let Some(active) = crate::jobs::snapshot().active {
                if !visible_sync {
                    if !active.modifying_destination {
                        return glib::ControlFlow::Continue;
                    }
                    show_sync_start(&ui, check);
                    visible_sync = true;
                }
                if ui.sub.text() != active.entry.detail {
                    ui.sub.set_text(&active.entry.detail);
                    ui.sub.set_tooltip_text(Some(&active.entry.detail));
                }
                ui.pause
                    .set_label(crate::jobs::pause_label(active.control_status));
                ui.controls
                    .set_sensitive(active.control_status != TransferStatus::Cancelling);
                if let Some((bytes, total)) = active.fraction {
                    ui.progress.set_text(Some("Aktuelle Datei"));
                    ui.progress
                        .set_fraction((bytes as f64 / total as f64).min(1.0));
                } else if active.control_status == TransferStatus::Running {
                    ui.progress.set_text(Some("Abgleich läuft …"));
                    ui.progress.pulse();
                }
            }
            glib::ControlFlow::Continue
        }
        Err(mpsc::TryRecvError::Disconnected) => {
            ui.control.borrow_mut().take();
            show_sync_errors(&ui, "Sync abgebrochen", "Starte den Abgleich erneut.", "");
            for status in &ui.targets {
                show_target_status(status, "Abgleich abgebrochen", &[], false);
            }
            ui.btn.set_sensitive(true);
            glib::ControlFlow::Break
        }
    });
}

fn fmt_rel(secs: Option<i64>) -> String {
    match secs {
        None => "noch nie".to_string(),
        Some(s) => {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let diff = (now - s).max(0);
            if diff < 60 {
                "gerade eben".to_string()
            } else if diff < 3600 {
                format!("vor {} Min", diff / 60)
            } else if diff < 86400 {
                format!("vor {} Std", diff / 3600)
            } else {
                format!("vor {} Tagen", diff / 86400)
            }
        }
    }
}

use super::*;
use crate::{
    app::backups::Operation,
    store::backup::{Report, Snapshot},
};

pub(crate) fn show(app: &mut App, ui: &mut Ui) {
    ui.separator();
    ui.label(bold("Резервные копии", 15.));
    ui.add_enabled_ui(!app.backups.running(), |ui| {
        if app.settings.restore_copy.is_some() {
            restore_form(app, ui);
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if compact_button(ui, "Создать копию").clicked() {
                app.storage_operation(Operation::Create);
            }
            if compact_button(ui, "Папка копий").clicked() {
                let folder = &app.backups.directory;
                if let Err(err) =
                    std::fs::create_dir_all(folder).and_then(|_| settings::open_folder(folder))
                {
                    app.backups.error = Some(format!("Не удалось открыть папку. {err}"));
                }
            }
            if compact_button(ui, "Обновить список").clicked() {
                app.backups.refresh();
            }
            if compact_button(ui, "Проверить хранилище")
                .on_hover_text(
                    "Проверить базу и размеры вложений, показать занятое место по форматам",
                )
                .clicked()
            {
                app.storage_operation(Operation::Inspect);
            }
        });
        ui.add(
            Label::new(small(app.backups.directory.to_string_lossy()))
                .wrap()
                .selectable(true),
        );
        choose(app, ui);
        schedule(app, ui);
    });
    if !app.backups.status.is_empty() {
        ui.horizontal_wrapped(|ui| {
            if app.backups.running() {
                ui.spinner();
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(100));
            }
            ui.add(
                Label::new(small(&app.backups.status))
                    .wrap()
                    .selectable(true),
            );
        });
    }
    if let Some(message) = &app.backups.error {
        ui.add(
            Label::new(RichText::new(message).color(palette(ui.ctx()).red))
                .wrap()
                .selectable(true),
        );
    }
    if let Some(report) = &app.backups.report {
        usage(ui, report);
    }
}

fn label(snapshot: &Snapshot) -> String {
    let kind = if snapshot.automatic {
        "Авто"
    } else {
        "Вручную"
    };
    let date = chrono::DateTime::from_timestamp(snapshot.created, 0)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%d.%m.%Y %H:%M:%S")
                .to_string()
        })
        .unwrap_or_default();
    format!("{date} · {kind}")
}

fn choose(app: &mut App, ui: &mut Ui) {
    ui.horizontal_wrapped(|ui| {
        let state = &mut app.backups;
        let selected = state.selected.as_deref();
        let text = state
            .snapshots
            .iter()
            .find(|s| selected == Some(s.path.as_path()))
            .map(label)
            .unwrap_or_else(|| {
                if selected.is_some() {
                    "Другая копия".into()
                } else {
                    "Копий пока нет".into()
                }
            });
        ComboBox::from_id_salt("saved-backups")
            .width(238.)
            .selected_text(text)
            .show_ui(ui, |ui| {
                for snapshot in &state.snapshots {
                    ui.selectable_value(
                        &mut state.selected,
                        Some(snapshot.path.clone()),
                        label(snapshot),
                    )
                    .on_hover_text(snapshot.path.display().to_string());
                }
            });
        #[cfg(windows)]
        if compact_button(ui, "Другая копия…").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .set_title("Выберите папку с файлом stash-backup.txt")
                .pick_folder()
            {
                state.selected = Some(path);
            }
        }
        if let Some(path) = state.selected.clone() {
            if compact_button(ui, "Проверить копию")
                .on_hover_text(path.display().to_string())
                .clicked()
            {
                app.storage_operation(Operation::Verify(path.clone()));
            }
            if compact_button(ui, "Восстановить…").clicked() {
                let parent = app.storage_path().parent().unwrap_or(app.storage_path());
                app.settings.restore_copy = Some((path, parent.to_string_lossy().into_owned()));
                app.backups.error = None;
                app.backups.status.clear();
                app.backups.report = None;
            }
        }
    });
}

fn usage(ui: &mut Ui, report: &Report) {
    use attachment::size;
    ui.label(small(format!(
        "Проверка пройдена. Записей — {}, вложений — {}. Всего {} с архивом и корзиной.",
        report.entries,
        report.files,
        size(report.total)
    )));
    Grid::new("storage-check")
        .num_columns(3)
        .spacing([20., 4.])
        .striped(true)
        .show(ui, |ui| {
            ui.label(bold("На диске", 13.));
            ui.label(bold("Файлов", 13.));
            ui.label(bold("Размер", 13.));
            ui.end_row();
            ui.label("База данных");
            ui.label("1");
            ui.label(size(report.database));
            ui.end_row();
            for group in &report.formats {
                let name = if group.format.is_empty() {
                    "Без расширения"
                } else {
                    &group.format
                };
                ui.label(name.chars().take(24).collect::<String>());
                ui.label(group.count.to_string());
                ui.label(size(group.bytes));
                ui.end_row();
            }
        });
}

fn restore_form(app: &mut App, ui: &mut Ui) {
    let Some((source, parent)) = &mut app.settings.restore_copy else {
        return;
    };
    ui.label(bold("Восстановить в новую папку?", 15.));
    ui.add(
        Label::new(small(format!("Копия · {}", source.display())))
            .wrap()
            .selectable(true),
    );
    ui.label("Если проверка пройдёт, Stash создаст новую папку Stash-restored-… в указанном каталоге и закроется. При следующем запуске откроется восстановленная библиотека. Прежняя библиотека и копия останутся на месте.");
    ui.horizontal_wrapped(|ui| {
        let width = (ui.available_width() - 115.).max(200.);
        ui.add(
            TextEdit::singleline(parent)
                .desired_width(width)
                .hint_text("Куда восстановить"),
        );
        #[cfg(windows)]
        if compact_button(ui, "Выбрать…").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .set_directory(parent.as_str())
                .set_title("В этой папке будет создана новая папка Stash-restored-…")
                .pick_folder()
            {
                *parent = path.to_string_lossy().into_owned();
            }
        }
    });
    let mut confirm = false;
    let mut cancel = false;
    ui.horizontal_wrapped(|ui| {
        confirm = primary(ui, "Восстановить и закрыть Stash").clicked();
        cancel = button(ui, "Отмена").clicked();
    });
    if confirm {
        let operation = Operation::Restore {
            source: source.clone(),
            parent: parent.as_str().into(),
        };
        app.storage_operation(operation);
    } else if cancel {
        app.settings.restore_copy = None;
        app.backups.error = None;
    }
}

fn schedule(app: &mut App, ui: &mut Ui) {
    use stash::location::BackupPolicy;
    ui.horizontal_wrapped(|ui| {
        let draft = &mut app.backups.edited;
        ui.checkbox(&mut draft.enabled, "Автокопии");
        ui.add_enabled_ui(draft.enabled, |ui| {
            ui.label("каждые");
            ui.add(
                DragValue::new(&mut draft.hours)
                    .range(1..=BackupPolicy::MAX_HOURS)
                    .suffix(" ч"),
            );
            ui.label("хранить");
            ui.add(
                DragValue::new(&mut draft.keep)
                    .range(1..=BackupPolicy::MAX_KEEP)
                    .suffix(" шт."),
            );
        });
        if *draft != app.backups.policy && compact_button(ui, "Сохранить расписание").clicked()
        {
            app.save_backup_policy();
            ui.ctx().request_repaint();
        }
    });
    if app.backups.edited.enabled || app.backups.policy.enabled {
        ui.label(small("Расписание действует, пока Stash запущен. После проверки новой копии удаляются только старые автокопии. Ручные сохраняются."));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::App as _;
    use stash::{location::Location, store::Store};

    fn frame(app: &mut App, ctx: &Context, events: Vec<Event>) -> FullOutput {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(990., 850.))),
            events,
            ..Default::default()
        };
        ctx.run(input, |ctx| {
            app.update(ctx, &mut eframe::Frame::_new_kittest())
        })
    }

    fn click(app: &mut App, ctx: &Context, button: &str) {
        // The centered settings modal settles after its content changes height.
        for _ in 0..4 {
            frame(app, ctx, vec![]);
        }
        let out = frame(app, ctx, vec![]);
        let pos = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == button => Some(t.pos + t.galley.size() / 2.),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing button {button:?}"));
        frame(app, ctx, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(
                app,
                ctx,
                vec![Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
        }
    }

    #[test]
    fn storage_settings_create_verify_and_cancel_restore_without_switching() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let location = Location::new(dir.path()).unwrap();
        let mut app = App::new(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            Store::open_profile(&location).unwrap(),
            location.clone(),
        );
        app.open_settings();
        app.settings.section = settings::Section::Storage;
        for label in ["Создать копию", "Проверить копию"] {
            click(&mut app, &ctx, label);
            let start = Instant::now();
            while app.backups.running() {
                frame(&mut app, &ctx, vec![]);
                assert!(start.elapsed().as_secs() < 15);
            }
            assert!(app.backups.error.is_none());
            assert!(
                app.backups.selected.is_some(),
                "{label:?} status={} open={} storage={}",
                app.backups.status,
                app.settings.open,
                app.settings.section == settings::Section::Storage
            );
        }
        assert!(app.backups.status.contains("совпадает"));
        click(&mut app, &ctx, "Восстановить…");
        assert!(app.settings.restore_copy.is_some());
        click(&mut app, &ctx, "Отмена");
        assert!(app.settings.restore_copy.is_none());
        assert_eq!(location.resolve().unwrap(), dir.path());
        click(&mut app, &ctx, "Автокопии");
        assert!(!location.backup_policy().enabled);
        click(&mut app, &ctx, "Сохранить расписание");
        assert!(location.backup_policy().enabled);
    }
}

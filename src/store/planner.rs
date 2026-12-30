//! Areas, projects and project headings are navigation, independent of tags.
//! A task may have one home. A heading can only belong to that same project.
use super::*;

pub(super) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS places (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            title TEXT NOT NULL,
            project INTEGER NOT NULL CHECK(project IN (0,1)),
            area INTEGER REFERENCES places(id) ON DELETE SET NULL,
            CHECK(project OR area IS NULL)
        );
        CREATE TABLE IF NOT EXISTS sections (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            title TEXT NOT NULL,
            project INTEGER NOT NULL REFERENCES places(id) ON DELETE CASCADE
        );
        CREATE TABLE IF NOT EXISTS task_locations (
            entry_id INTEGER PRIMARY KEY REFERENCES entries(id) ON DELETE CASCADE,
            place INTEGER NOT NULL REFERENCES places(id) ON DELETE CASCADE,
            section INTEGER REFERENCES sections(id) ON DELETE SET NULL
        );",
    )?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Place {
    pub id: i64,
    pub title: String,
    pub project: bool,
    pub area: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct Section {
    pub id: i64,
    pub title: String,
    pub project: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Location {
    pub place: i64,
    pub section: Option<i64>,
}

#[derive(Default)]
pub struct Planner {
    pub places: Vec<Place>,
    pub sections: Vec<Section>,
    pub locations: HashMap<i64, Location>,
    counts: HashMap<i64, (usize, usize)>,
}

impl Planner {
    pub fn place(&self, id: i64) -> Option<&Place> {
        self.places
            .binary_search_by_key(&id, |p| p.id)
            .ok()
            .map(|i| &self.places[i])
    }
    pub fn location(&self, task: i64) -> Option<Location> {
        self.locations.get(&task).copied()
    }
    pub fn progress(&self, id: i64) -> (usize, usize) {
        self.counts.get(&id).copied().unwrap_or_default()
    }
}

fn title(value: &str) -> Result<&str> {
    let name = value.trim();
    ensure!(
        !name.is_empty() && !name.contains(['\n', '\r']) && name.chars().count() <= 180,
        "Введите название в одну строку (до 180 символов)"
    );
    Ok(name)
}

fn check_area(db: &Connection, project: bool, area: Option<i64>) -> Result<()> {
    if let Some(area) = area {
        ensure!(
            project
                && db
                    .prepare_cached("SELECT 1 FROM places WHERE id=? AND NOT project")?
                    .exists([area])?,
            "Проект можно добавить только в существующую область"
        );
    }
    Ok(())
}

pub(super) fn assign(db: &Connection, task: i64, loc: Location) -> Result<()> {
    ensure!(
        db.prepare_cached(
            "SELECT 1 FROM entries e JOIN content c ON c.rowid=e.id
        WHERE e.id=? AND e.syntax IS NULL AND e.id NOT IN (SELECT entry_id FROM shelves)
        AND stash_tasks(c.body) AND NOT stash_note(c.body,c.tags)"
        )?
        .exists([task])?,
        "Сначала создайте самостоятельную задачу"
    );
    if let Some(section) = loc.section {
        ensure!(
            db.prepare_cached("SELECT 1 FROM sections WHERE id=? AND project=?")?
                .exists([section, loc.place])?,
            "Раздел недоступен в этом проекте"
        );
    }
    db.execute(
        "INSERT INTO task_locations(entry_id,place,section) VALUES(?,?,?)
        ON CONFLICT(entry_id) DO UPDATE SET place=excluded.place,section=excluded.section",
        params![task, loc.place, loc.section],
    )?;
    Ok(())
}

impl Store {
    pub fn places(&self) -> Result<Planner> {
        let mut view = Planner::default();
        let db = &self.db;
        let mut places =
            db.prepare_cached("SELECT id,title,project,area FROM places ORDER BY id")?;
        for p in places.query_map([], |r| {
            Ok(Place {
                id: r.get(0)?,
                title: r.get(1)?,
                project: r.get(2)?,
                area: r.get(3)?,
            })
        })? {
            view.places.push(p?);
        }
        let mut sections =
            db.prepare_cached("SELECT id,title,project FROM sections ORDER BY id")?;
        for h in sections.query_map([], |r| {
            Ok(Section {
                id: r.get(0)?,
                title: r.get(1)?,
                project: r.get(2)?,
            })
        })? {
            view.sections.push(h?);
        }
        Ok(view)
    }

    pub fn planner(&self, tasks: &[tasks::Task]) -> Result<Planner> {
        let mut view = self.places()?;
        let mut locations = self
            .db
            .prepare_cached("SELECT entry_id,place,section FROM task_locations")?;
        for loc in locations.query_map([], |r| {
            Ok((
                r.get(0)?,
                Location {
                    place: r.get(1)?,
                    section: r.get(2)?,
                },
            ))
        })? {
            let (id, location) = loc?;
            view.locations.insert(id, location);
        }
        // The agenda contains active entries, including the journal. Archived
        // and trashed entries keep their location for restoration.
        let mut seen = HashSet::new();
        for task in tasks {
            let Some(loc) = view.location(task.entry_id) else {
                continue;
            };
            if !seen.insert(task.entry_id) {
                continue;
            }
            let parent = view.place(loc.place).and_then(|p| p.area);
            for key in [Some(loc.place), parent].into_iter().flatten() {
                let (done, total) = view.counts.entry(key).or_default();
                *done += usize::from(task.done);
                *total += 1;
            }
        }
        Ok(view)
    }

    pub fn add_place(&mut self, name: &str, project: bool, area: Option<i64>) -> Result<i64> {
        check_area(&self.db, project, area)?;
        self.db.execute(
            "INSERT INTO places(title,project,area) VALUES(?,?,?)",
            params![title(name)?, project, area],
        )?;
        Ok(self.db.last_insert_rowid())
    }

    pub fn rename_place(&mut self, id: i64, name: &str, area: Option<i64>) -> Result<()> {
        let project = self
            .db
            .query_row("SELECT project FROM places WHERE id=?", [id], |r| r.get(0))?;
        check_area(&self.db, project, area)?;
        self.db.execute(
            "UPDATE places SET title=?,area=? WHERE id=?",
            params![title(name)?, area, id],
        )?;
        Ok(())
    }

    pub fn delete_place(&mut self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM places WHERE id=?", [id])?;
        Ok(())
    }

    pub fn add_section(&mut self, project: i64, name: &str) -> Result<i64> {
        ensure!(self.db.execute("INSERT INTO sections(title,project) SELECT ?,id FROM places WHERE id=? AND project",
            params![title(name)?,project])?==1,"Добавить раздел можно только внутри проекта");
        Ok(self.db.last_insert_rowid())
    }

    pub fn rename_section(&mut self, id: i64, name: &str) -> Result<()> {
        ensure!(
            self.db.execute(
                "UPDATE sections SET title=? WHERE id=?",
                params![title(name)?, id]
            )? == 1,
            "Раздел больше не существует"
        );
        Ok(())
    }

    pub fn delete_section(&mut self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM sections WHERE id=?", [id])?;
        Ok(())
    }

    pub fn assign_task(&mut self, task: i64, loc: Option<Location>) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(loc) = loc {
            assign(&tx, task, loc)?;
        } else {
            tx.execute("DELETE FROM task_locations WHERE entry_id=?", [task])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn insert_placed_task(
        &mut self,
        draft: &Draft,
        note_id: Option<i64>,
        location: Location,
    ) -> Result<i64> {
        self.save_sync(SaveTo::PlacedTask(note_id, location), draft, None)
    }

    pub fn insert_at(&mut self, draft: &Draft, loc: Option<Location>) -> Result<i64> {
        self.save_sync(
            loc.map_or(SaveTo::New, |loc| SaveTo::PlacedTask(None, loc)),
            draft,
            None,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::links::Target;

    fn task(title: &str) -> Draft {
        Draft {
            body: title.into(),
            tags: vec!["tasks".into()],
            ..Default::default()
        }
    }

    fn snapshot(db: &Store) -> Result<Planner> {
        let mut index = LibraryIndex::default();
        let (links, mut tasks, mut catalog) = db.refresh_index(&mut index)?;
        index.agenda(&links, &mut tasks, &mut catalog);
        db.planner(&tasks)
    }

    #[test]
    fn removing_last_legacy_due_date_keeps_the_task_in_its_project() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let id = db.insert(&Draft {
            body: "- [ ] План @due(2027-01-03)".into(),
            ..Default::default()
        })?;
        let project = db.add_place("Q1", true, None)?;
        db.assign_task(
            id,
            Some(Location {
                place: project,
                section: None,
            }),
        )?;
        let task = db.tasks()?.remove(0);
        db.edit_task(
            &task,
            &tasks::TaskDraft {
                due: None,
                ..(&task).into()
            },
        )?;
        assert_eq!(snapshot(&db)?.progress(project), (0, 1));
        assert!(db.links()?.task_block(id).is_some());
        Ok(())
    }

    #[test]
    fn headings_progress_and_removal_preserve_tasks_across_reopen() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let work = db.add_place("Работа", false, None)?;
        let other = db.add_place("Личное", false, None)?;
        let project = db.add_place("Выпуск", true, Some(work))?;
        let heading = db.add_section(project, "Тесты")?;
        let loc = Location {
            place: project,
            section: Some(heading),
        };
        let one = db.insert_at(&task("Первое\n- [x] шаг\n- [ ] ещё один"), Some(loc))?;
        let two = db.insert_at(
            &task("Второе"),
            Some(Location {
                place: project,
                section: None,
            }),
        )?;
        let t = db.tasks()?.into_iter().find(|t| t.entry_id == one).unwrap();
        db.set_task_done(&t, true)?;
        drop(db);
        let mut db = Store::open(dir.path())?;
        let planner = snapshot(&db)?;
        assert_eq!(planner.progress(project), (1, 2));
        assert_eq!(planner.progress(work), (1, 2));
        assert_eq!(planner.location(one), Some(loc));
        assert_eq!(planner.location(two).unwrap().section, None);
        db.change_shelf(&[one], ShelfAction::Trash, 4)?;
        assert_eq!(snapshot(&db)?.progress(project), (0, 1));
        db.change_shelf(&[one], ShelfAction::Restore, 5)?;
        db.rename_place(project, "Релиз", Some(other))?;
        db.rename_section(heading, "Регрессия")?;
        let planner = snapshot(&db)?;
        assert_eq!(planner.progress(work), (0, 0));
        assert_eq!(planner.progress(other), (1, 2));
        assert_eq!(planner.sections[0].title, "Регрессия");
        db.delete_place(other)?;
        assert_eq!(snapshot(&db)?.place(project).unwrap().area, None);
        db.delete_section(heading)?;
        assert_eq!(
            snapshot(&db)?.location(one),
            Some(Location {
                place: project,
                section: None
            })
        );
        db.delete_place(project)?;
        assert!(snapshot(&db)?.locations.is_empty());
        assert_eq!(db.search("", false, 4)?.len(), 2);
        Ok(())
    }

    #[test]
    fn placement_is_atomic_even_when_combined_with_note_insertion() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        let a = db.add_place("A", false, None)?;
        let p = db.add_place("P", true, Some(a))?;
        let other = db.add_place("Q", true, None)?;
        assert!(db.add_place("invalid", true, Some(p)).is_err());
        assert!(db.rename_place(a, "area", Some(a)).is_err());
        assert!(db.add_section(a, "not a project").is_err());
        let h = db.add_section(p, "Heading")?;
        let loc = Location {
            place: p,
            section: Some(h),
        };
        let wrong = Location {
            place: other,
            ..loc
        };
        let note = db.insert(&Draft {
            body: "# План".into(),
            ..Default::default()
        })?;
        assert!(db.assign_task(note, Some(loc)).is_err());
        assert!(db
            .insert_placed_task(&task("reject"), Some(note), wrong)
            .is_err());
        assert!(db
            .insert_placed_task(&task("reject"), Some(9999), loc)
            .is_err());
        assert_eq!(db.editor_entry(note)?.body, "# План");
        assert!(db.tasks()?.is_empty());
        let id = db.insert_placed_task(&task("Разобрать [[План]]"), Some(note), loc)?;
        assert!(db.assign_task(id, Some(wrong)).is_err());
        assert_eq!(snapshot(&db)?.location(id), Some(loc));
        let links = db.links()?;
        assert_eq!(links.task_parents(id), &[note]);
        let target = Target::Task(id, 2);
        assert!(links
            .outgoing(target)
            .iter()
            .any(|i| i.target == Target::Note(note)));
        db.assign_task(id, None)?;
        assert_eq!(snapshot(&db)?.location(id), None);
        assert_eq!(db.links()?.task_parents(id), &[note]);
        Ok(())
    }
}

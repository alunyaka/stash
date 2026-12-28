//! CI enforces work and retention bounds, not machine-dependent timings.
//! Opt-in release measurements always use a fresh, disposable library.
use anyhow::Result;
use stash::store::{Draft, Filter, Incoming, LibraryIndex, Store};
use std::{hint::black_box, time::Instant};

#[test]
fn old_pages_keep_one_complete_body_and_preserve_order() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let large = "лог ".repeat(2048);
    for id in 1..=144 {
        db.insert(&Draft {
            body: format!("{id} {large}"),
            tags: vec!["Проект/Код".into()],
            ..Default::default()
        })?;
    }
    for id in [2, 4, 6, 8, 10] {
        db.set_note_pin(id, Some("Проект"), true)?;
    }
    let query = "#проект";
    let filter = Filter::Notes;
    let all = db.search_filtered(query, filter, 144, true)?;
    for (pos, row) in all.iter().enumerate().step_by(3) {
        let before = db.preceding(query, filter, true, row.id, 12)?;
        assert!(before
            .iter()
            .copied()
            .eq(all[..pos].iter().rev().take(12).map(|r| r.id)));
        let mut page = db.list_page(query, filter, 13, true, Some(row.id))?;
        assert!(page
            .iter()
            .map(|r| r.id)
            .eq(all[pos..].iter().take(13).map(|r| r.id)));
        assert!(page
            .iter()
            .all(|r| !r.has_full_body() && r.body.len() <= 1024));
        db.load_body(&mut page[0])?;
        assert_eq!(page[0].body, row.body);
        assert!(
            page.iter()
                .skip(1)
                .map(|r| r.body.capacity())
                .sum::<usize>()
                <= 12 * 1024
        );
    }
    Ok(())
}

fn elapsed(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1000.
}

fn median(mut measurements: Vec<f64>) -> f64 {
    measurements.sort_by(f64::total_cmp);
    let n = measurements.len();
    (measurements[n / 2] + measurements[(n - 1) / 2]) / 2.
}

#[test]
#[ignore = "release benchmark on synthetic databases"]
fn measure_library() -> Result<()> {
    for size in [100, 1000, 10000] {
        let dir = tempfile::tempdir()?;
        let mut db = Store::open(dir.path())?;
        for i in 1..=size {
            let mut body = format!("# Заметка {i}\n\n");
            body.push_str(
                &"Проверяем отчёт по проекту и обновляем список документов к совещанию. ".repeat(5),
            );
            if i % 10 == 0 {
                body.push_str(&format!("\n- [ ] Проверить письмо {i}\n"));
            }
            if i % 5 == 0 {
                body.push_str(&format!("\nСм. [[Заметка {}]]\n", i - 1));
            }
            db.insert(&Draft {
                body,
                tags: vec![format!("Работа/Проект{}", i % 40)],
                ..Default::default()
            })?;
        }
        let mut cache = LibraryIndex::default();
        let mut snapshot = db.refresh_index(&mut cache)?;
        let mut rows = db.list_page("", Filter::Notes, 101, true, None)?;
        assert_eq!(snapshot.2.notes, size);
        assert_eq!(snapshot.1.len(), size / 10);
        let mut stars = vec![];
        for pass in 0..10 {
            let start = Instant::now();
            let value = pass % 2 == 0;
            db.set_starred(rows[0].id, value)?;
            rows[0].starred = value;
            snapshot.2.starred = usize::from(value);
            black_box((&snapshot, &rows));
            stars.push(elapsed(start));
        }
        let mut inserts = vec![];
        for pass in 0..4 {
            let start = Instant::now();
            db.insert(&Draft {
                body: format!("Мысль {pass}"),
                ..Default::default()
            })?;
            snapshot = db.refresh_index(&mut cache)?;
            rows = db.list_page("", Filter::Notes, 101, true, None)?;
            black_box((&snapshot, &rows));
            inserts.push(elapsed(start));
        }
        assert_eq!(snapshot.2.notes, size + 4);
        let mut pages = vec![];
        for _ in 0..15 {
            let start = Instant::now();
            let mut page = db.list_page("", Filter::Notes, 101, true, None)?;
            db.load_body(&mut page[0])?;
            black_box(&page);
            pages.push(elapsed(start));
        }
        println!(
            "{size} records, median ms: star {:.3}, insert+refresh {:.3}, page {:.3}",
            median(stars),
            median(inserts),
            median(pages)
        );
    }
    Ok(())
}

#[test]
#[ignore = "release benchmark with a 128 MiB disposable attachment"]
fn measure_appending_an_image() -> Result<()> {
    use std::io::Write;
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(dir.path())?;
    let path = dir.path().join("input.log");
    let line =
        "2026-03-04 10:11:33 INFO Test successful from server 001, event=connection, user=test";
    let block = format!("{line:<127}\n").repeat(8192);
    let mut file = std::fs::File::create(&path)?;
    for _ in 0..128 {
        file.write_all(block.as_bytes())?;
    }
    file.sync_all()?;
    drop(file);
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(1, 1).write_to(&mut png, image::ImageFormat::Png)?;
    let png = png.into_inner();
    let mut times = vec![];
    for pass in 0..3 {
        let mut draft = Draft {
            body: format!("Данные {pass}"),
            files: vec![Incoming::File(path.clone())],
            ..Default::default()
        };
        db.insert(&draft)?;
        let original = db.search("", false, 1)?.remove(0);
        let retained = original.files[0].path.clone();
        draft.files = vec![Incoming::File(retained.clone()), Incoming::Png(png.clone())];
        let start = Instant::now();
        db.update_checked(&original, &draft)?;
        times.push(elapsed(start));
        assert_eq!(db.search("", false, 1)?[0].files[0].path, retained);
        db.delete(original.id)?;
    }
    println!(
        "128 MiB log + {} B PNG, median edit {:.3} ms",
        png.len(),
        median(times)
    );
    Ok(())
}

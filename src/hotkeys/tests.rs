use super::registry::{Backend, Registry};
use super::*;
use crate::location::Location;
use std::{cell::Cell, collections::HashSet, fs, io, rc::Rc};

#[test]
fn profile_defaults_round_trip_reset_and_validation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let profile = Location::new(dir.path())?;
    let path = dir.path().join("hotkeys.txt");
    let defaults = profile.hotkeys()?;
    assert!(!path.exists());
    assert_eq!(
        defaults.encode()?,
        "compose=Ctrl+Alt+Space\nsearch=Ctrl+Alt+F\ncapture=Ctrl+Alt+C\ntask=Ctrl+Alt+T"
    );
    let custom =
        Bindings::decode("compose=off\r\nsearch=Ctrl+Shift+F11\r\ncapture=Alt+Shift+9\r\n")?;
    profile.save_hotkeys(custom)?;
    assert_eq!(Location::new(dir.path())?.hotkeys()?, custom);
    let mut invalid = custom;
    invalid.0[0] = invalid.0[1];
    assert!(profile.save_hotkeys(invalid).is_err());
    assert_eq!(profile.hotkeys()?, custom);
    profile.save_hotkeys(defaults)?;
    assert_eq!(profile.hotkeys()?, defaults);
    for value in [
        "C",
        "Ctrl+C",
        "Ctrl+Alt+F12",
        "Ctrl+Alt+",
        "Win+Shift+F",
        "off\nextra",
    ] {
        fs::write(&path, format!("compose=off\nsearch=off\ncapture={value}"))?;
        assert!(profile.hotkeys().is_err(), "{value}");
    }
    fs::write(path, [b'x'; 257])?;
    assert!(profile.hotkeys().is_err());
    Ok(())
}

#[test]
fn old_profiles_keep_their_shortcuts_and_the_task_binding_can_be_customized() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let profile = Location::new(dir.path())?;
    let file = dir.path().join("hotkeys.txt");
    let old = "compose=off\r\nsearch=Ctrl+Shift+Q\r\ncapture=Ctrl+Alt+C\r\n";
    assert_eq!(
        Bindings::decode("compose=off\nsearch=off\ncapture=off")?,
        Bindings::OFF
    );
    fs::write(&file, old)?;
    let keys = profile.hotkeys()?;
    assert_eq!(keys.get(Command::Task), Some(Command::Task.default_chord()));
    assert_eq!(keys.get(Command::Compose), None);
    assert_eq!(fs::read_to_string(&file)?, old);
    fs::write(&file, old.replace("Ctrl+Shift+Q", "Ctrl+Alt+T"))?;
    let used = profile.hotkeys()?;
    assert_eq!(used.get(Command::Search), keys.get(Command::Task));
    assert_eq!(used.get(Command::Task), None);
    for task in ["off", "Alt+Shift+F4"] {
        let custom = Bindings::decode(&format!("{old}task={task}"))?;
        profile.save_hotkeys(custom)?;
        assert_eq!(profile.hotkeys()?, custom);
        assert!(custom.encode()?.ends_with(&format!("task={task}")));
    }
    for invalid in [
        "task=Ctrl+Alt+C",
        "task=",
        "other=off",
        "task=off\ntask=off",
    ] {
        assert!(Bindings::decode(&format!("{old}{invalid}")).is_err());
    }
    Ok(())
}

#[test]
fn every_offered_chord_has_a_unique_id_and_round_trips() -> Result<()> {
    let mut ids = HashSet::new();
    for (modifiers, _) in MODIFIERS {
        for key in keys() {
            let chord = Chord { modifiers, key };
            assert!(chord.id() < 0xc000 && ids.insert(chord.id()));
            assert_eq!(Chord::parse(&chord.to_string())?, chord);
        }
    }
    Ok(())
}

#[derive(Default)]
struct Fake {
    held: HashSet<usize>,
    busy: Rc<Cell<Option<Chord>>>,
    stuck: Option<Chord>,
    calls: usize,
}

impl Backend for &mut Fake {
    fn register(&mut self, chord: Chord) -> io::Result<()> {
        self.calls += 1;
        if self.busy.get() == Some(chord) {
            return Err(io::Error::other("busy"));
        }
        assert!(self.held.insert(chord.id()), "double registration");
        Ok(())
    }

    fn unregister(&mut self, chord: Chord) -> io::Result<()> {
        self.calls += 1;
        if self.stuck == Some(chord) {
            return Err(io::Error::other("stuck"));
        }
        assert!(self.held.remove(&chord.id()), "unexpected release");
        Ok(())
    }
}

fn custom() -> Bindings {
    Bindings::decode("compose=Ctrl+Shift+J\nsearch=Ctrl+Shift+K\ncapture=off\ntask=off").unwrap()
}

fn check(reg: &Registry<&mut Fake>, expected: Bindings) {
    for (cmd, key) in expected.enabled() {
        assert_eq!(reg.lookup(key.id()), Some((cmd, key)));
    }
}

#[test]
fn swap_needs_no_os_changes_and_shutdown_releases_everything() -> Result<()> {
    let mut os = Fake::default();
    let mut reg = Registry::new(&mut os);
    let mut swapped = reg.start(Bindings::default())?;
    swapped.0.swap(0, 2);
    reg.apply(swapped, |_| Ok(())).0?;
    check(&reg, swapped);
    drop(reg);
    assert_eq!(os.calls, 2 * COMMANDS.len());
    assert!(os.held.is_empty());
    Ok(())
}

#[test]
fn conflict_after_one_reservation_and_save_error_both_restore_old_set() -> Result<()> {
    let old = Bindings::default();
    let mut os = Fake {
        busy: Rc::new(Cell::new(custom().0[1])),
        ..Fake::default()
    };
    let mut reg = Registry::new(&mut os);
    reg.start(old)?;
    let err = reg
        .apply(custom(), |_| panic!("unexpected write"))
        .0
        .unwrap_err();
    assert!(err.to_string().contains("Ctrl+Shift+K"));
    check(&reg, old);
    assert!(reg.lookup(custom().0[0].unwrap().id()).is_none());
    let mut next = custom();
    next.0[1] = None;
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("file");
    fs::write(&file, "old")?;
    let location = Location::new(&file)?;
    assert!(reg
        .apply(next, |keys| location.save_hotkeys(keys))
        .0
        .is_err());
    check(&reg, old);
    assert_eq!(fs::read_to_string(file)?, "old");
    drop(reg);
    assert_eq!(os.calls, 2 * COMMANDS.len() + 5); // initial/final, 2 attempts + rollback, 1 + rollback
    assert!(os.held.is_empty());
    Ok(())
}

#[test]
fn startup_conflict_preserves_other_commands_and_allows_replacement() -> Result<()> {
    let defaults = Bindings::default();
    let mut os = Fake {
        busy: Rc::new(Cell::new(defaults.0[1])),
        ..Fake::default()
    };
    let mut reg = Registry::new(&mut os);
    let partial = reg.start(defaults)?;
    let mut expected = defaults;
    expected.0[1] = None;
    assert_eq!(partial, expected);
    check(&reg, partial);
    let mut duplicate = defaults;
    duplicate.0[1] = duplicate.0[0];
    assert!(reg.apply(duplicate, |_| panic!("invalid")).0.is_err());
    reg.apply(custom(), |_| Ok(())).0?;
    check(&reg, custom());
    for (_, old) in defaults.enabled() {
        assert!(reg.lookup(old.id()).is_none());
    }
    reg.apply(Bindings::OFF, |_| Ok(())).0?;
    drop(reg);
    assert!(os.held.is_empty());
    Ok(())
}

#[test]
fn failed_release_is_reported_and_cannot_trigger_capture() -> Result<()> {
    let old = Bindings::default();
    let mut os = Fake {
        stuck: old.0[2],
        ..Fake::default()
    };
    let mut reg = Registry::new(&mut os);
    reg.start(old)?;
    let (result, warnings) = reg.apply(Bindings::OFF, |_| Ok(()));
    assert_eq!(result?, Bindings::OFF);
    assert_eq!(warnings.len(), 1);
    assert!(reg.lookup(old.0[2].unwrap().id()).is_none());
    reg.apply(old, |_| Ok(())).0?;
    check(&reg, old);
    Ok(())
}

#[test]
fn retry_after_conflict_then_reset_survives_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let profile = Location::new(dir.path())?;
    let save = |set| profile.save_hotkeys(set);
    save(custom())?;
    let mut os = Fake::default();
    let busy = Rc::clone(&os.busy);
    busy.set(custom().get(Command::Search));
    let mut reg = Registry::new(&mut os);
    let partial = reg.start(profile.hotkeys()?)?;
    assert_eq!(partial.get(Command::Search), None);
    assert!(reg.apply(custom(), save).0.is_err());
    check(&reg, partial);
    busy.set(None);
    reg.apply(custom(), save).0?;
    check(&reg, custom());
    let defaults = Bindings::default();
    busy.set(defaults.get(Command::Capture));
    assert!(reg.apply(defaults, save).0.is_err());
    assert_eq!(profile.hotkeys()?, custom());
    check(&reg, custom());
    busy.set(None);
    reg.apply(defaults, save).0?;
    drop(reg);
    let mut restarted = Registry::new(&mut os);
    assert_eq!(restarted.start(profile.hotkeys()?)?, defaults);
    check(&restarted, defaults);
    Ok(())
}

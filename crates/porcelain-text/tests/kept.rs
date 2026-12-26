use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use porcelain_text::file::{Encoding, Ending};
use porcelain_text::kept::{Note, Place, left};
use porcelain_text::{Chosen, Rope};

#[test]
fn what_nobody_holds_comes_back() {
    let state = std::env::temp_dir().join(format!("text-kept-{}", std::process::id()));
    // SAFETY: the only test in here.
    unsafe { std::env::set_var("XDG_STATE_HOME", &state) };
    let folder = state.join("porcelain/text-editor");
    assert!(left().is_empty());
    let place = Place::new().unwrap();
    let text = Rope::from_str("Žlutý\n🙂");
    let path = Path::new("/home/x/a b.txt");
    let chosen = Chosen { from: 3, caret: 99 };
    let note = Note::new(
        Some(path),
        Encoding::Windows1250,
        Ending::CrLf,
        None,
        chosen,
    );
    place.keep(&note, &Rope::from_str("before")).unwrap();
    place.keep(&note, &text).unwrap();
    for entry in fs::read_dir(&folder).unwrap() {
        let mode = entry.unwrap().metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    assert!(left().is_empty(), "it is held");
    drop(place);
    let back = left();
    assert_eq!(back.len(), 1);
    assert!(left().is_empty(), "only one gets it");
    let (seen, rope) = back[0].read().unwrap();
    assert_eq!((&seen, &rope), (&note, &text));
    assert_eq!(seen.path().as_deref(), Some(path));
    assert_eq!(seen.chosen(&rope), Chosen { from: 3, caret: 12 });
    back[0].forget();
    drop(back);
    assert!(left().is_empty());
    assert_eq!(fs::read_dir(folder).unwrap().count(), 0);
    fs::remove_dir_all(state).unwrap();
}

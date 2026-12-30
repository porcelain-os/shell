//! Our list: every entry says what has to be said, and nothing that nobody understands.

use std::fs;
use std::path::Path;

use porcelain_apps::list::{Known, find_in};
use porcelain_apps::look::is_name;
use porcelain_apps::reader::Kind;

const KEYS: [&str; 14] = [
    "name",
    "deb",
    "rpm",
    "from",
    "deb update",
    "rpm update",
    "deb update aarch64",
    "rpm update aarch64",
    "picture",
    "with",
    "off",
    "needs",
    "instead",
    "note",
];

#[test]
fn every_entry_is_whole() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/apps");
    let mut packages = Vec::new();
    for file in fs::read_dir(&folder).unwrap().flatten() {
        let (path, text) = (file.path(), fs::read_to_string(file.path()).unwrap());
        let name = path.display();
        let lines = text.lines().filter(|line| !line.starts_with('#'));
        for line in lines.filter(|line| !line.is_empty()) {
            let (key, value) = line
                .split_once(" = ")
                .unwrap_or_else(|| panic!("{name}: {line}"));
            assert!(
                KEYS.contains(&key) && !value.trim().is_empty(),
                "{name}: {line}"
            );
            if key.contains("update") {
                let fine = ["https://", "github "]
                    .iter()
                    .any(|start| value.starts_with(start));
                assert!(fine, "{name}: {line}");
            }
            assert!(
                key != "needs" || ["a driver", "the system"].contains(&value),
                "{name}: {line}"
            );
        }
        let app = Known::read(&text);
        assert!(!app.name.is_empty() && !app.from.is_empty(), "{name}");
        // All of a server for many people is nobody's.
        let shared = [
            "github.com",
            "githubusercontent.com",
            "gitlab.com",
            "sourceforge.net",
        ];
        let all = app.from.iter().filter(|from| !from.contains('/'));
        assert!(
            !all.clone()
                .any(|from| shared.iter().any(|s| from.ends_with(s))),
            "{name}"
        );
        for kind in [Kind::Debian, Kind::Fedora] {
            for package in app.packages(kind) {
                assert!(is_name(package), "{name}: {package}");
                assert_eq!(find_in(&folder, kind, package).unwrap().name, app.name);
                packages.push((kind, package.clone()));
            }
        }
    }
    let count = packages.len();
    packages.sort();
    packages.dedup();
    assert!(
        count > 10 && packages.len() == count,
        "a package belongs to one app"
    );
}

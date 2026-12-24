//! Every line of `icons/icons.txt` is its original in the repo's `icons/`, unchanged: Feather's, or
//! Lucide's where Feather has none.

use std::path::Path;

const ICONS: &str = include_str!("../icons/icons.txt");

/// An original as SVG path data. Its lines, circles and boxes become paths; paths stay as they are.
fn as_paths(svg: &str) -> String {
    let document = roxmltree::Document::parse(svg).unwrap();
    let shapes = document
        .root_element()
        .children()
        .filter(|n| n.is_element());
    let paths: Vec<String> = shapes
        .map(|shape| {
            let text = |name| shape.attribute(name).unwrap_or("0");
            let number = |name| text(name).parse::<f64>().unwrap();
            match shape.tag_name().name() {
                "path" => text("d").to_owned(),
                "line" => format!("M{} {}L{} {}", text("x1"), text("y1"), text("x2"), text("y2")),
                kind @ ("polyline" | "polygon") => {
                    let numbers: Vec<&str> = text("points").split([' ', ',']).collect();
                    let points: Vec<String> = numbers.chunks(2).map(|p| p.join(" ")).collect();
                    let end = if kind == "polygon" { "Z" } else { "" };
                    format!("M{}{end}", points.join("L"))
                }
                "circle" => {
                    let (x, y, r) = (number("cx"), number("cy"), number("r"));
                    let (left, right) = (x - r, x + r);
                    format!(
                        "M{left} {y}A{r} {r} 0 0 1 {right} {y}A{r} {r} 0 0 1 {left} {y}Z"
                    )
                }
                "rect" => {
                    let (left, top) = (number("x"), number("y"));
                    let (right, bottom) = (left + number("width"), top + number("height"));
                    let r = number("rx");
                    let (l, t, r_, b) = (left + r, top + r, right - r, bottom - r);
                    if r == 0. {
                        format!("M{left} {top}L{right} {top}L{right} {bottom}L{left} {bottom}Z")
                    } else {
                        let round = format!("A{r} {r} 0 0 1");
                        format!(
                            "M{l} {top}L{r_} {top}{round} {right} {t}L{right} {b}{round} {r_} {bottom}\
                             L{l} {bottom}{round} {left} {b}L{left} {t}{round} {l} {top}Z"
                        )
                    }
                }
                other => panic!("no icon had a <{other}> yet: add it here"),
            }
        })
        .collect();
    paths.join(" ")
}

#[test]
fn every_icon_is_its_original() {
    let icons = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../icons");
    let mut wrong = String::new();
    for line in ICONS.lines().filter(|line| !line.starts_with('#')) {
        let (name, ours) = line.split_once('\t').expect("a name, a tab, the lines");
        // The kit's short name for Lucide's "ethernet-port".
        let file = if name == "ethernet" {
            "ethernet-port"
        } else {
            name
        };
        let original = ["feather", "lucide"].iter().find_map(|from| {
            std::fs::read_to_string(icons.join(from).join(file).with_extension("svg")).ok()
        });
        match original.as_deref().map(as_paths) {
            None => wrong += &format!("{name} has no original in icons/\n"),
            Some(theirs) if theirs != ours => {
                wrong +=
                    &format!("{name} isn't its original. The line should be:\n{name}\t{theirs}\n");
            }
            Some(_) => {}
        }
    }
    assert!(wrong.is_empty(), "\n{wrong}");
}

//! What Settings and the Terminal say about the OS and the computer. Anything unknown is left out.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader};
use std::path::Path;

/// Names of PCI devices, from the hwdata package.
const PCI_NAMES: &str = "/usr/share/hwdata/pci.ids";

pub struct About {
    pub version: String,
    /// Name and what it is. There can be two graphics chips.
    pub details: Vec<(&'static str, Vec<String>)>,
}

/// Reads files, and the free space of the disk. Starts no other program, and wakes no graphics
/// chip that sleeps: the kernel answers for it.
pub fn read() -> About {
    let text = |path: &str| fs::read_to_string(path).unwrap_or_default();
    let dmi = |name: &str| text(&format!("/sys/class/dmi/id/{name}"));
    let cpuinfo = text("/proc/cpuinfo");
    let device = device(
        &dmi("sys_vendor"),
        &dmi("product_name"),
        &dmi("product_version"),
    )
    // ARM computers have no DMI, but name themselves in their device tree.
    .or_else(|| known(&text("/proc/device-tree/model")));
    let one = |value: Option<String>| Vec::from_iter(value);
    let name = computer_name(&text("/proc/sys/kernel/hostname"));
    let made = built(&text("/usr/share/porcelain/release"));
    let mut details = vec![
        ("Computer name", one(name)),
        ("Device", one(device)),
        ("Processor", one(processor(&cpuinfo))),
        ("Graphics", graphics(&cpuinfo)),
        ("Memory", one(memory(&text("/proc/meminfo")))),
        ("Storage", one(storage())),
        ("System updated", one(made)),
    ];
    details.retain(|(_, values)| !values.is_empty());
    About {
        version: version(&text("/etc/os-release")),
        details,
    }
}

/// The version that runs, with the day it was made: "Porcelain OS 0.1 (24 December 2026)".
pub fn now() -> String {
    let release = fs::read_to_string("/usr/share/porcelain/release").unwrap_or_default();
    let name = release.lines().next().unwrap_or("Porcelain OS");
    match built(&release) {
        Some(day) => format!("{name} ({day})"),
        None => name.to_owned(),
    }
}

/// Porcelain's own version. `VERSION_ID` is not it: that one stays what the system's tools need.
fn version(os_release: &str) -> String {
    os_release
        .lines()
        .find_map(|line| line.strip_prefix("IMAGE_VERSION="))
        .unwrap_or_default()
        .trim_matches('"')
        .to_owned()
}

/// A name the computer's maker filled in, tidied up; `None` for the usual placeholders.
fn known(name: &str) -> Option<String> {
    let name = name.replace('\0', "");
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let placeholder = [
        "to be filled by o.e.m.",
        "system manufacturer",
        "system product name",
        "default string",
        "unknown",
        "none",
    ];
    (!name.is_empty() && !placeholder.contains(&name.to_lowercase().as_str())).then_some(name)
}

fn computer_name(hostname: &str) -> Option<String> {
    // "localhost" is what a computer without a name is called.
    known(hostname).filter(|name| name != "localhost" && name != "(none)")
}

/// Makers as people know them, instead of the company's full name.
const MAKERS: [(&str, &str); 7] = [
    ("ASUSTeK", "ASUS"),
    ("Dell", "Dell"),
    ("Gigabyte", "Gigabyte"),
    ("Hewlett-Packard", "HP"),
    ("LENOVO", "Lenovo"),
    ("Micro-Star", "MSI"),
    ("Microsoft", "Microsoft"),
];

fn device(vendor: &str, product: &str, version: &str) -> Option<String> {
    // Lenovo gives a code as the product, and the name as its version.
    let product = if vendor.trim() == "LENOVO" {
        known(version).or_else(|| known(product))
    } else {
        known(product)
    };
    let vendor = known(vendor).map(|vendor| {
        let maker = MAKERS.iter().find(|(start, _)| vendor.starts_with(start));
        maker.map_or(vendor, |(_, name)| (*name).to_owned())
    });
    match (vendor, product) {
        (Some(vendor), Some(product)) => {
            let brand = vendor.split(' ').next().unwrap_or_default().to_lowercase();
            if product.to_lowercase().starts_with(&brand) {
                Some(product)
            } else {
                Some(format!("{vendor} {product}"))
            }
        }
        (vendor, product) => product.or(vendor),
    }
}

/// "Intel(R) Core(TM) i5-8250U CPU @ 1.60GHz" reads "Intel Core i5-8250U".
fn processor(cpuinfo: &str) -> Option<String> {
    let name = cpuinfo
        .lines()
        .find(|line| line.starts_with("model name"))?
        .split_once(':')?
        .1
        .replace("(R)", "")
        .replace("(TM)", "")
        .replace("(tm)", "");
    let name = name.split(" @ ").next().unwrap_or_default();
    let name = name.split(" with ").next().unwrap_or_default();
    let name = name.split(" w/ ").next().unwrap_or_default();
    let words = name
        .split_whitespace()
        .filter(|w| !matches!(*w, "CPU" | "Processor") && !w.ends_with("-Core"))
        .collect::<Vec<_>>();
    known(&words.join(" "))
}

/// The memory built in. Linux sees a little less than that, so it's rounded up to the next
/// amount computers are sold with.
fn memory(meminfo: &str) -> Option<String> {
    let kib: f64 = meminfo
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))?
        .trim()
        .trim_end_matches(" kB")
        .parse()
        .ok()?;
    let gib = kib / 1024. / 1024.;
    let step = match gib {
        g if g <= 4. => 1.,
        g if g <= 16. => 2.,
        g if g <= 32. => 4.,
        _ => 8.,
    };
    Some(format!("{} GB", (gib / step).ceil() * step))
}

/// The files are on the biggest part of the main disk, which people's own files share with the
/// system. In the units disks are sold in.
fn storage() -> Option<String> {
    let disk = rustix::fs::statvfs("/var").ok()?;
    space(disk.f_blocks * disk.f_frsize, disk.f_bavail * disk.f_frsize)
}

/// In the units disks are sold in: "4.3 GB". Less than a gigabyte in megabytes.
pub fn size(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb.round() >= 1000. {
        format!("{} TB", (gb / 100.).round() / 10.)
    } else if gb >= 10. {
        format!("{} GB", gb.round())
    } else if gb >= 0.95 {
        format!("{} GB", (gb * 10.).round() / 10.)
    } else {
        format!("{} MB", (gb * 1000.).round())
    }
}

fn space(total: u64, free: u64) -> Option<String> {
    (total > 0).then(|| format!("{} free of {}", size(free), size(total)))
}

/// The day this version of the system was made, "Built: 2026-12-22T18:19Z" in its own file.
/// When it was installed is only for administrators to know.
pub fn built(release: &str) -> Option<String> {
    let date = release
        .lines()
        .find_map(|line| line.strip_prefix("Built:"))?
        .trim()
        .split('T')
        .next()?;
    let mut parts = date.split('-').map(|part| part.parse::<usize>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    let months = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let month = months.get(month.checked_sub(1)?)?;
    Some(format!("{day} {month} {year}"))
}

/// A graphics chip, by its PCI numbers.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Chip {
    vendor: u16,
    device: u16,
    /// Shows the first picture when the computer starts; in a laptop, that is the one built into
    /// the processor.
    first: bool,
}

/// The readable names of the computer's graphics chips.
fn graphics(cpuinfo: &str) -> Vec<String> {
    let mut chips = chips(Path::new("/sys/bus/pci/devices"));
    chips.sort_by_key(|chip| !chip.first);
    if chips.is_empty() {
        return Vec::new();
    }
    let names = match File::open(PCI_NAMES) {
        Ok(file) => pci_names(BufReader::new(file), &chips).unwrap_or_default(),
        Err(err) => {
            log::warn!("can't read {PCI_NAMES}: {err}");
            Vec::new()
        }
    };
    let mut found = Vec::new();
    for (i, chip) in chips.iter().enumerate() {
        let name = names.get(i).map_or("", String::as_str);
        if let Some(name) = graphics_name(chip.vendor, name, cpuinfo)
            && !found.contains(&name)
        {
            found.push(name);
        }
    }
    found
}

fn chips(devices: &Path) -> Vec<Chip> {
    let mut folders: Vec<_> = fs::read_dir(devices)
        .into_iter()
        .flatten()
        .flatten()
        .map(|device| device.path())
        .collect();
    folders.sort();
    folders
        .iter()
        .filter_map(|folder| {
            let number = |file: &str| {
                let text = fs::read_to_string(folder.join(file)).ok()?;
                u32::from_str_radix(text.trim().trim_start_matches("0x"), 16).ok()
            };
            // Display controllers: with a screen's socket, without one, and others.
            (number("class")? >> 16 == 0x03).then_some(())?;
            Some(Chip {
                vendor: number("vendor")? as u16,
                device: number("device")? as u16,
                first: number("boot_vga") == Some(1),
            })
        })
        .collect()
}

/// The names of these devices in the list, or an empty one. It has a line for each vendor
/// ("10de  NVIDIA Corporation"), and under it its devices ("\t1d13  GP108M [GeForce MX250]").
fn pci_names(mut list: impl BufRead, chips: &[Chip]) -> io::Result<Vec<String>> {
    let mut names = vec![String::new(); chips.len()];
    let number = |text: &[u8]| u16::from_str_radix(str::from_utf8(text.get(..4)?).ok()?, 16).ok();
    let mut vendor = None;
    let mut line = Vec::new();
    while names.iter().any(String::is_empty) {
        line.clear();
        if list.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        match line.as_slice() {
            // Makers of graphics cards, a comment, or the list of classes at the end.
            [b'\t', b'\t', ..] | [b'#' | b'\n', ..] => {}
            [b'C', b' ', ..] => break,
            [b'\t', device @ ..] => {
                for (chip, name) in chips.iter().zip(&mut names) {
                    if vendor == Some(chip.vendor) && number(device) == Some(chip.device) {
                        *name = String::from_utf8_lossy(&device[4..]).trim().to_owned();
                    }
                }
            }
            line => vendor = number(line),
        }
    }
    Ok(names)
}

/// "GP108M [GeForce MX250]" reads "NVIDIA GeForce MX250": the name it's sold under, never the
/// engineers' one in front. One name often stands for several chips.
fn graphics_name(vendor: u16, name: &str, cpuinfo: &str) -> Option<String> {
    let (maker, plain, brands): (_, _, &[&str]) = match vendor {
        0x8086 => ("Intel", "Graphics", &["UHD ", "HD ", "Iris ", "Arc "]),
        0x1002 => ("AMD", "Radeon Graphics", &["Radeon ", "FirePro "]),
        0x10de => (
            "NVIDIA",
            "Graphics",
            &["GeForce ", "Quadro ", "RTX ", "GTX ", "TITAN "],
        ),
        // A virtual machine's, or a server's.
        _ => return None,
    };
    let inside = name
        .rsplit_once('[')
        .and_then(|(_, rest)| rest.split_once(']'))
        .map(|(inside, _)| inside);
    let sold = inside
        .filter(|name| brands.iter().any(|brand| name.contains(brand)))
        .or_else(|| {
            let start = brands.iter().filter_map(|brand| name.find(brand)).min()?;
            Some(&name[start..])
        });
    // AMD's processors name the chip inside them, sometimes better than the list does.
    let own = (vendor == 0x1002).then(|| radeon(cpuinfo)).flatten();
    let name = match (sold.map(alternatives), own) {
        (None, own) => own.unwrap_or_else(|| plain.to_owned()),
        (Some(names), Some(own)) if own.contains(numbered) && same_model(&names, &own) => own,
        (Some(names), _) => match names.as_slice() {
            [] => plain.to_owned(),
            [name] => name.clone(),
            [first, second] => format!("{first} or {second}"),
            [first, ..] => series(first),
        },
    };
    let name = name.trim_start_matches(maker).trim();
    Some(format!("{maker} {name}"))
}

fn numbered(c: char) -> bool {
    c.is_ascii_digit()
}

/// The names in "Radeon 880M / 890M", without what only shops and engineers care about.
fn alternatives(sold: &str) -> Vec<String> {
    let sold = sold.replace("Lite Hash Rate", "").replace("(TM)", "");
    let mut names: Vec<String> = Vec::new();
    for part in sold.split('/') {
        let extra = ["Mobile", "Max-Q", "Series", "GPU", "Gfx"];
        let words: Vec<&str> = part
            .split_whitespace()
            .filter(|word| !extra.contains(word))
            .collect();
        let name = words.join(" ");
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// The graphics that an AMD processor names: "AMD Ryzen 7 7840U w/ Radeon 780M Graphics".
fn radeon(cpuinfo: &str) -> Option<String> {
    let model = cpuinfo
        .lines()
        .find(|line| line.starts_with("model name"))?;
    let name = alternatives(&model[model.find("Radeon")?..])
        .into_iter()
        .next()?;
    // "Radeon Graphics" is a whole name, "Radeon 780M" too.
    Some(match name.strip_suffix(" Graphics") {
        Some(short) if short.contains(numbered) => short.to_owned(),
        _ => name,
    })
}

/// Whether the processor's own name for its graphics is one of these.
fn same_model(names: &[String], own: &str) -> bool {
    let model = own.split(' ').find(|word| word.contains(numbered));
    names
        .iter()
        .any(|name| name.split(' ').any(|word| Some(word) == model))
}

/// "Radeon RX 6600" of "Radeon RX 6600/6600 XT/6600M" stands for all of them.
fn series(first: &str) -> String {
    let mut words = Vec::new();
    for word in first.split(' ') {
        words.push(word);
        if word.contains(numbered) {
            break;
        }
    }
    format!("{} series", words.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_device_once() {
        let of = |vendor, product, version| device(vendor, product, version).unwrap_or_default();
        assert_eq!(
            of("Acer\n", "Aspire A515-51G\n", "V1.12\n"),
            "Acer Aspire A515-51G"
        );
        assert_eq!(of("HP", "HP ProBook 450 G5", "\n"), "HP ProBook 450 G5");
        assert_eq!(
            of("LENOVO", "82KU", "IdeaPad 3 15ALC6"),
            "Lenovo IdeaPad 3 15ALC6"
        );
        assert_eq!(of("LENOVO", "82KU", " "), "Lenovo 82KU");
        assert_eq!(
            of("ASUSTeK COMPUTER INC.", "ROG Zephyrus G14 GA401IV", "1.0"),
            "ASUS ROG Zephyrus G14 GA401IV"
        );
        assert_eq!(of("Dell Inc.", "XPS 13 9310", ""), "Dell XPS 13 9310");
        assert_eq!(
            device("System manufacturer", "To Be Filled By O.E.M.", ""),
            None
        );
        assert_eq!(device("", "", ""), None);
    }

    #[test]
    fn a_computer_without_a_name_has_none() {
        assert_eq!(computer_name("porcelain\n").as_deref(), Some("porcelain"));
        assert_eq!(computer_name("localhost\n"), None);
    }

    #[test]
    fn processors_read_plainly() {
        let of = |name: &str| processor(&format!("processor\t: 0\nmodel name\t: {name}\n"));
        assert_eq!(
            of("Intel(R) Core(TM) i5-8250U CPU @ 1.60GHz").as_deref(),
            Some("Intel Core i5-8250U")
        );
        assert_eq!(
            of("AMD Ryzen 7 5700U with Radeon Graphics").as_deref(),
            Some("AMD Ryzen 7 5700U")
        );
        assert_eq!(
            of("AMD Ryzen 5 3600 6-Core Processor").as_deref(),
            Some("AMD Ryzen 5 3600")
        );
        assert_eq!(
            of("AMD Ryzen 7 7840U w/ Radeon  780M Graphics").as_deref(),
            Some("AMD Ryzen 7 7840U")
        );
        assert_eq!(processor("processor\t: 0\nBogoMIPS\t: 48.00\n"), None);
    }

    #[test]
    fn memory_is_what_the_computer_was_sold_with() {
        let of = |kib: u64| memory(&format!("MemTotal:       {kib} kB\nMemFree: 1 kB\n"));
        assert_eq!(of(7_956_340).as_deref(), Some("8 GB"));
        assert_eq!(of(3_900_000).as_deref(), Some("4 GB"));
        assert_eq!(of(16_250_000).as_deref(), Some("16 GB"));
        assert_eq!(of(65_500_000).as_deref(), Some("64 GB"));
        assert_eq!(memory(""), None);
    }

    #[test]
    fn the_version_comes_from_os_release() {
        let os_release = "NAME=\"Porcelain OS\"\nVERSION_ID=45\n";
        assert_eq!(version(os_release), "");
        assert_eq!(
            version(&format!("{os_release}IMAGE_VERSION=\"0.1\"\n")),
            "0.1"
        );
        assert_eq!(version(""), "");
    }

    /// Lines as they are in pci.ids.
    const NAMES: &str = "\
# Syntax: vendor, device, subsystem
1002  Advanced Micro Devices, Inc. [AMD/ATI]
\t150e  Strix [Radeon 880M / 890M]
\t15bf  Phoenix1
\t15d8  Picasso/Raven 2 [Radeon Vega Series / Radeon Vega Mobile Series]
\t164c  Lucienne
\t1681  Rembrandt [Radeon 680M]
\t73ff  Navi 23 [Radeon RX 6600/6600 XT/6600M]
\t\t1043 05d5  DUAL-RX6600-8G
10de  NVIDIA Corporation
\t1d10  GP108M [GeForce MX150]
\t\t1025 1193  Aspire A515-51G
\t2504  GA106 [GeForce RTX 3060 Lite Hash Rate]
\t28e0  AD107M [GeForce RTX 4060 Max-Q / Mobile]
1af4  Red Hat, Inc.
\t1050  Virtio 1.0 GPU
8086  Intel Corporation
\t5917  Kaby Lake-R GT2 [UHD Graphics 620]
\t64a0  Core Ultra 200V Series Processors Arc Graphics 130V/140V GPU
\t7d55  Meteor Lake-P [Intel Arc Graphics]
\t9a49  TigerLake-LP GT2 [Iris Xe Graphics]
C 03  Display controller
\t00  VGA compatible controller
";

    fn chip(vendor: u16, device: u16) -> Chip {
        Chip {
            vendor,
            device,
            first: false,
        }
    }

    #[test]
    fn graphics_have_the_name_they_are_sold_under() {
        let of = |vendor, device, processor: &str| {
            let names = pci_names(NAMES.as_bytes(), &[chip(vendor, device)]).unwrap();
            let cpuinfo = format!("processor\t: 0\nmodel name\t: {processor}\n");
            graphics_name(vendor, &names[0], &cpuinfo).unwrap_or_default()
        };
        // The Acer Aspire 5 has both.
        let i5 = "Intel(R) Core(TM) i5-8250U CPU @ 1.60GHz";
        assert_eq!(of(0x8086, 0x5917, i5), "Intel UHD Graphics 620");
        assert_eq!(of(0x10de, 0x1d10, i5), "NVIDIA GeForce MX150");
        // Other laptops.
        assert_eq!(of(0x8086, 0x9a49, i5), "Intel Iris Xe Graphics");
        assert_eq!(of(0x8086, 0x7d55, i5), "Intel Arc Graphics");
        assert_eq!(of(0x8086, 0x64a0, i5), "Intel Arc Graphics 130V or 140V");
        assert_eq!(of(0x10de, 0x28e0, i5), "NVIDIA GeForce RTX 4060");
        assert_eq!(
            of(0x1002, 0x164c, "AMD Ryzen 7 5700U with Radeon Graphics"),
            "AMD Radeon Graphics"
        );
        assert_eq!(
            of(
                0x1002,
                0x15d8,
                "AMD Ryzen 5 3500U with Radeon Vega Mobile Gfx"
            ),
            "AMD Radeon Vega"
        );
        assert_eq!(
            of(0x1002, 0x15bf, "AMD Ryzen 7 7840U w/ Radeon  780M Graphics"),
            "AMD Radeon 780M"
        );
        assert_eq!(
            of(0x1002, 0x150e, "AMD Ryzen AI 9 HX 370 w/ Radeon 890M"),
            "AMD Radeon 890M"
        );
        assert_eq!(of(0x1002, 0x150e, i5), "AMD Radeon 880M or 890M");
        assert_eq!(
            of(0x1002, 0x1681, "AMD Ryzen 7 6800H with Radeon Graphics"),
            "AMD Radeon 680M"
        );
        // Desktops with a card.
        let r5 = "AMD Ryzen 5 3600 6-Core Processor";
        assert_eq!(of(0x10de, 0x2504, r5), "NVIDIA GeForce RTX 3060");
        assert_eq!(of(0x1002, 0x73ff, r5), "AMD Radeon RX 6600 series");
        // Newer than the list, and a virtual machine's.
        assert_eq!(of(0x10de, 0xffff, r5), "NVIDIA Graphics");
        assert_eq!(of(0x1af4, 0x1050, r5), "");
    }

    #[test]
    fn finds_every_graphics_chip() {
        let devices = std::env::temp_dir().join(format!("porcelain-pci-{}", std::process::id()));
        for (address, class, vendor, device, first) in [
            ("0000:00:02.0", "0x030000", "0x8086", "0x5917", Some("1")),
            ("0000:00:1f.3", "0x040100", "0x8086", "0x9d71", None),
            ("0000:01:00.0", "0x030200", "0x10de", "0x1d10", None),
        ] {
            let folder = devices.join(address);
            fs::create_dir_all(&folder).unwrap();
            for (file, text) in [
                ("class", Some(class)),
                ("vendor", Some(vendor)),
                ("device", Some(device)),
                ("boot_vga", first),
            ] {
                if let Some(text) = text {
                    fs::write(folder.join(file), format!("{text}\n")).unwrap();
                }
            }
        }
        let found = chips(&devices);
        fs::remove_dir_all(&devices).unwrap();
        assert_eq!(
            found,
            [
                Chip {
                    first: true,
                    ..chip(0x8086, 0x5917)
                },
                chip(0x10de, 0x1d10)
            ]
        );
        assert_eq!(
            pci_names(NAMES.as_bytes(), &found).unwrap(),
            [
                "Kaby Lake-R GT2 [UHD Graphics 620]",
                "GP108M [GeForce MX150]"
            ]
        );
    }

    #[test]
    fn storage_is_in_the_units_disks_are_sold_in() {
        let of = |total, free| space(total, free).unwrap_or_default();
        assert_eq!(
            of(255_400_000_000, 201_300_000_000),
            "201 GB free of 255 GB"
        );
        assert_eq!(of(1_999_800_000_000, 999_700_000_000), "1 TB free of 2 TB");
        assert_eq!(of(63_300_000_000, 4_260_000_000), "4.3 GB free of 63 GB");
        assert_eq!(space(0, 0), None);
    }

    #[test]
    fn the_day_the_system_was_made() {
        assert_eq!(
            built("Porcelain OS\nBase: Fedora bootc 45\nBuilt: 2026-12-22T18:19Z\n").as_deref(),
            Some("22 December 2026")
        );
        assert_eq!(built("Built: soon\n"), None);
        assert_eq!(built(""), None);
    }
}

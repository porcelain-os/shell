//! What the About page says about the OS and the computer. Anything unknown is left out.

use std::fs;

pub struct About {
    pub version: String,
    /// Name and value: Device, Processor, Memory.
    pub facts: Vec<(&'static str, String)>,
}

pub fn read() -> About {
    let text = |path: &str| fs::read_to_string(path).unwrap_or_default();
    let dmi = |name: &str| text(&format!("/sys/class/dmi/id/{name}"));
    let device = device(&dmi("sys_vendor"), &dmi("product_name"))
        // ARM computers have no DMI, but name themselves in their device tree.
        .or_else(|| known(&text("/proc/device-tree/model")));
    let facts = [
        ("Device", device),
        ("Processor", processor(&text("/proc/cpuinfo"))),
        ("Memory", memory(&text("/proc/meminfo"))),
    ];
    About {
        version: version(&text("/etc/os-release")),
        facts: facts
            .into_iter()
            .filter_map(|(name, value)| Some((name, value?)))
            .collect(),
    }
}

fn version(os_release: &str) -> String {
    os_release
        .lines()
        .find_map(|line| line.strip_prefix("VERSION_ID="))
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

fn device(vendor: &str, product: &str) -> Option<String> {
    match (known(vendor), known(product)) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_device_once() {
        assert_eq!(
            device("Acer\n", "Aspire A515-51G\n").as_deref(),
            Some("Acer Aspire A515-51G")
        );
        assert_eq!(
            device("HP", "HP ProBook 450 G5").as_deref(),
            Some("HP ProBook 450 G5")
        );
        assert_eq!(
            device("System manufacturer", "To Be Filled By O.E.M."),
            None
        );
        assert_eq!(device("", ""), None);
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
        assert_eq!(version("NAME=\"Porcelain OS\"\nVERSION_ID=\"45\"\n"), "45");
        assert_eq!(version(""), "");
    }
}

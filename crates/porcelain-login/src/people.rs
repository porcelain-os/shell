//! Who can log in.

use std::fs;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub uid: u32,
    /// The account's name, as the system knows it.
    pub login: String,
    /// The name people read.
    pub name: String,
}

/// The numbers that accounts of people have. The others belong to the system.
const PEOPLE: std::ops::RangeInclusive<u32> = 1000..=60_000;

pub fn all() -> Vec<Person> {
    match fs::read_to_string("/etc/passwd") {
        Ok(text) => parse(&text),
        Err(err) => {
            log::error!("can't read who can log in: {err}");
            Vec::new()
        }
    }
}

fn parse(text: &str) -> Vec<Person> {
    let people = text.lines().filter_map(|line| {
        let fields: Vec<&str> = line.split(':').collect();
        let [login, _, uid, _, about, _, shell] = fields[..] else {
            return None;
        };
        let uid = uid.parse().ok()?;
        if !PEOPLE.contains(&uid) || shell.ends_with("nologin") || shell.ends_with("/false") {
            return None;
        }
        // The rest of that field is an office and phone numbers.
        let full = about.split(',').next().unwrap_or("").trim();
        let name = if full.is_empty() { login } else { full };
        Some(Person {
            uid,
            login: login.to_owned(),
            name: name.to_owned(),
        })
    });
    people.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_people() {
        let people = parse(
            "root:x:0:0:Super User:/root:/bin/bash\n\
             greetd:x:978:978::/var/lib/greetd:/usr/sbin/nologin\n\
             anna:x:1000:1000:Anna Berg,Office 5:/var/home/anna:/bin/bash\n\
             backup:x:1001:1001::/var/home/backup:/usr/sbin/nologin\n\
             jan:x:1002:1002::/var/home/jan:/bin/bash\nbroken\n\
             nobody:x:65534:65534:Nobody:/:/usr/sbin/nologin\n",
        );
        let names: Vec<_> = people
            .iter()
            .map(|p| (p.uid, &*p.login, &*p.name))
            .collect();
        assert_eq!(names, [(1000, "anna", "Anna Berg"), (1002, "jan", "jan")]);
    }
}

//! Talks to greetd, which checks the password (with PAM) and starts the desktop.
//!
//! Every message is JSON after its length, in the computer's own byte order. See `greetd-ipc(7)`.

use std::io::{Read, Write};

use anyhow::{Context as _, bail, ensure};
use serde_json::{Value, json};

/// The program that starts the desktop.
pub const DESKTOP: &str = "niri-session";
/// What it says goes to the journal: a word on the console would show before the desktop does.
const QUIET_DESKTOP: [&str; 4] = ["systemd-cat", "--identifier", DESKTOP, DESKTOP];
/// What the system knows about the desktop before it starts.
const ABOUT: [&str; 3] = [
    "XDG_SESSION_TYPE=wayland",
    "XDG_SESSION_DESKTOP=niri",
    "XDG_CURRENT_DESKTOP=niri",
];
/// No answer of greetd's is longer.
const LONGEST: u32 = 1 << 20;

/// How it went.
#[derive(Debug, PartialEq, Eq)]
pub enum End {
    /// The desktop starts once the login screen is gone.
    In,
    Wrong,
}

/// What the system has to say or to ask in between.
pub trait Person {
    /// Asks for something else than the password, like a new one. `None` stops.
    fn asks(&mut self, what: &str, secret: bool) -> Option<String>;
    fn says(&mut self, what: &str);
}

fn send(line: &mut impl Write, message: &Value) -> anyhow::Result<()> {
    let text = serde_json::to_vec(message)?;
    line.write_all(&u32::try_from(text.len())?.to_ne_bytes())?;
    line.write_all(&text)?;
    Ok(())
}

fn receive(line: &mut impl Read) -> anyhow::Result<Value> {
    let mut length = [0; 4];
    line.read_exact(&mut length).context("greetd is gone")?;
    let length = u32::from_ne_bytes(length);
    ensure!(length <= LONGEST, "greetd says too much");
    let mut text = vec![0; length as usize];
    line.read_exact(&mut text)?;
    Ok(serde_json::from_slice(&text)?)
}

/// Logs `login` in with this password.
pub fn log_in(
    line: &mut (impl Read + Write),
    login: &str,
    password: String,
    person: &mut impl Person,
) -> anyhow::Result<End> {
    let end = try_to(line, login, password, person);
    if !matches!(end, Ok(End::In)) {
        // Otherwise greetd still waits for this one, the next time.
        send(line, &json!({ "type": "cancel_session" }))?;
        receive(line)?;
    }
    end
}

fn try_to(
    line: &mut (impl Read + Write),
    login: &str,
    password: String,
    person: &mut impl Person,
) -> anyhow::Result<End> {
    let mut password = Some(password);
    send(
        line,
        &json!({ "type": "create_session", "username": login }),
    )?;
    loop {
        let answer = receive(line)?;
        let text = |name: &str| answer[name].as_str().unwrap_or("").trim().to_owned();
        match answer["type"].as_str() {
            Some("success") => break,
            Some("auth_message") => {
                let what = text("auth_message");
                let kind = text("auth_message_type");
                let reply = match kind.as_str() {
                    "secret" if password.is_some() => password.take(),
                    "secret" | "visible" => match person.asks(&what, kind == "secret") {
                        Some(reply) => Some(reply),
                        None => return Ok(End::Wrong),
                    },
                    _ => {
                        person.says(&what);
                        None
                    }
                };
                send(
                    line,
                    &json!({ "type": "post_auth_message_response", "response": reply }),
                )?;
            }
            Some("error") if text("error_type") == "auth_error" => return Ok(End::Wrong),
            Some("error") => bail!("greetd: {}", text("description")),
            other => bail!("greetd said {other:?}"),
        }
    }
    send(
        line,
        &json!({ "type": "start_session", "cmd": QUIET_DESKTOP, "env": ABOUT }),
    )?;
    let answer = receive(line)?;
    ensure!(
        answer["type"] == "success",
        "the desktop can't start: {}",
        answer["description"]
    );
    Ok(End::In)
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;
    use std::thread;

    use super::*;

    #[derive(Default)]
    struct Anna(Vec<String>);

    impl Person for Anna {
        fn asks(&mut self, what: &str, secret: bool) -> Option<String> {
            self.0.push(format!("{what} {secret}"));
            Some("new".to_owned())
        }
        fn says(&mut self, what: &str) {
            self.0.push(what.to_owned());
        }
    }

    /// A greetd that gives these answers, and what it was told.
    fn play(answers: Vec<Value>) -> (anyhow::Result<End>, Anna, Vec<Value>) {
        let (mut ours, mut theirs) = UnixStream::pair().unwrap();
        let greetd = thread::spawn(move || {
            let mut told = Vec::new();
            for answer in answers {
                told.push(receive(&mut theirs).unwrap());
                send(&mut theirs, &answer).unwrap();
            }
            told
        });
        let mut anna = Anna::default();
        let end = log_in(&mut ours, "anna", "secret".to_owned(), &mut anna);
        (end, anna, greetd.join().unwrap())
    }

    fn asks(kind: &str, what: &str) -> Value {
        json!({ "type": "auth_message", "auth_message_type": kind, "auth_message": what })
    }

    #[test]
    fn the_right_password() {
        let done = json!({ "type": "success" });
        let (end, anna, told) = play(vec![asks("secret", "Password: "), done.clone(), done]);
        assert_eq!(end.unwrap(), End::In);
        assert!(anna.0.is_empty());
        assert_eq!(told[0]["username"], "anna");
        assert_eq!(told[1]["response"], "secret");
        assert_eq!(told[2]["cmd"], json!(QUIET_DESKTOP));
    }

    #[test]
    fn a_wrong_password_is_canceled() {
        let wrong = json!({ "type": "error", "error_type": "auth_error", "description": "AUTH" });
        let done = json!({ "type": "success" });
        let (end, _, told) = play(vec![asks("secret", "Password:"), wrong, done]);
        assert_eq!(end.unwrap(), End::Wrong);
        assert_eq!(told[2]["type"], "cancel_session");
    }

    #[test]
    fn a_password_that_is_too_old() {
        let done = json!({ "type": "success" });
        let (end, anna, told) = play(vec![
            asks("secret", "Password:"),
            asks("info", "Your password is too old."),
            asks("secret", "New password:"),
            done.clone(),
            done,
        ]);
        assert_eq!(end.unwrap(), End::In);
        assert_eq!(anna.0, ["Your password is too old.", "New password: true"]);
        assert_eq!(told[2]["response"], Value::Null);
        assert_eq!(told[3]["response"], "new");
    }
}

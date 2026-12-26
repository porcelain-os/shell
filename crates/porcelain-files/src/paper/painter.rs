//! Has the pages read and drawn, one thing after the other, on its own thread. The reader itself
//! is another program, in a locked room.

use std::fs::File;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::thread;

use porcelain_pdf::{Fault, Letters, Part, Room, Start};

use crate::viewer::Pixels;

pub enum Ask {
    Open(String),
    Draw(Part),
    /// The same, for the list of pages.
    Small(Part),
    Letters(usize),
}

pub enum Answer {
    Opened(Result<Vec<(f32, f32)>, Fault>),
    Drawn(Part, Result<Pixels, Fault>),
    Small(Part, Result<Pixels, Fault>),
    Letters(usize, Result<Letters, Fault>),
}

/// Ends when it is dropped, after what it is at.
pub struct Painter {
    ask: Sender<Ask>,
}

impl Painter {
    /// Opens the file, too.
    pub fn new(
        start: Arc<dyn Start>,
        path: PathBuf,
        password: String,
        tell: impl Fn(Answer) + Send + 'static,
    ) -> Self {
        let (ask, asked) = channel();
        let _ = ask.send(Ask::Open(password));
        let run = move || {
            let mut reader = Reader {
                start,
                path,
                open: None,
                room: None,
            };
            while let Ok(ask) = asked.recv() {
                tell(reader.answer(ask));
            }
        };
        let started = thread::Builder::new()
            .name("viewer-pages".into())
            .spawn(run);
        if let Err(err) = started {
            log::warn!("no thread: {err}");
        }
        Self { ask }
    }

    pub fn ask(&self, ask: Ask) {
        let _ = self.ask.send(ask);
    }
}

struct Reader {
    start: Arc<dyn Start>,
    path: PathBuf,
    /// Stays the same file, even if another one takes its place. With what opened it.
    open: Option<(File, String)>,
    room: Option<Room>,
}

impl Reader {
    fn answer(&mut self, ask: Ask) -> Answer {
        match ask {
            Ask::Open(password) => Answer::Opened(self.open(password)),
            Ask::Draw(part) => Answer::Drawn(part, self.draw(part)),
            Ask::Small(part) => Answer::Small(part, self.draw(part)),
            Ask::Letters(page) => {
                let letters = self.ask(|room| room.letters(page as u32));
                Answer::Letters(page, letters)
            }
        }
    }

    fn open(&mut self, password: String) -> Result<Vec<(f32, f32)>, Fault> {
        if self.open.is_none() {
            let file = File::open(&self.path).map_err(|err| {
                log::info!("can't open {}: {err}", self.path.display());
                Fault::Broken
            })?;
            self.open = Some((file, String::new()));
        }
        let Some((file, before)) = &mut self.open else {
            return Err(Fault::Broken);
        };
        let (room, sizes) = Room::open(&*self.start, file, &password)?;
        (*before, self.room) = (password, Some(room));
        Ok(sizes)
    }

    /// Another one, if the last one didn't get to the end of something.
    fn room(&mut self) -> Result<&mut Room, Fault> {
        if self.room.is_none() {
            let (file, password) = self.open.as_ref().ok_or(Fault::Broken)?;
            self.room = Some(Room::open(&*self.start, file, password)?.0);
        }
        self.room.as_mut().ok_or(Fault::NoRoom)
    }

    fn ask<T>(&mut self, ask: impl Fn(&mut Room) -> Result<T, Fault>) -> Result<T, Fault> {
        let mut what = self.room().and_then(&ask);
        // It may have stopped long before, and not because of this.
        if matches!(what, Err(Fault::Gone)) {
            self.room = None;
            what = self.room().and_then(&ask);
        }
        if matches!(what, Err(Fault::Gone | Fault::Slow)) {
            self.room = None;
        }
        what
    }

    fn draw(&mut self, part: Part) -> Result<Pixels, Fault> {
        self.ask(|room| {
            let mut pixels = Pixels::new(part.width, part.height);
            room.draw(part, pixels.make_mut_bytes())?;
            Ok(pixels)
        })
    }
}

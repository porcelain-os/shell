//! The program that reads the video. It gets the file, a line to the Viewer and the memory for the
//! pictures, and nothing else.

use std::collections::VecDeque;
use std::ffi::{CStr, c_int, c_void};
use std::fs::File;
use std::io;
use std::os::fd::{AsFd as _, AsRawFd as _, BorrowedFd, FromRawFd as _, IntoRawFd as _, OwnedFd};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use anyhow::{Context as _, ensure};
use libloading::os::unix::{Library, RTLD_GLOBAL, RTLD_NOW};
use porcelain_room::May;

use crate::ff::*;
use crate::picture::{self, Facts, Light, Look, Matrix};
use crate::{Ask, Fault, RATE, Tell};

/// The number under which this program finds the memory for the pictures.
pub const AREA: c_int = 3;
/// How it ends when the downloaded files don't fit.
pub const UNFIT: i32 = 3;

/// All it can have, counting what is only mapped: the pictures alone are 768 MB of that.
const MOST_MEMORY: u64 = 6 << 30;
/// So much sound is sent ahead, in seconds.
const AHEAD: f64 = 1.; // not a design value
/// When the sound is so far behind the pictures in the file, there is none here.
const SILENT: f64 = 2.; // not a design value
/// No more of the file than this is kept for later.
const MOST_PACKETS: usize = 256 << 20;
/// Pictures that are later than this are left out, but not for longer than the second.
const LATE: f64 = 0.15; // not a design value
const STILL: Duration = Duration::from_millis(250); // not a design value

/// FFmpeg itself, in five parts. Later ones need earlier ones.
const PARTS: [(&str, u32); 5] = [
    ("libavutil.so", LIBAVUTIL_VERSION_MAJOR),
    ("libswresample.so", LIBSWRESAMPLE_VERSION_MAJOR),
    ("libswscale.so", LIBSWSCALE_VERSION_MAJOR),
    ("libavcodec.so", LIBAVCODEC_VERSION_MAJOR),
    ("libavformat.so", LIBAVFORMAT_VERSION_MAJOR),
];

/// Says that the downloaded files are the reason.
#[derive(Debug)]
struct Unfit;

impl std::fmt::Display for Unfit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the downloaded decoder doesn't fit")
    }
}

impl std::error::Error for Unfit {}

/// What the program ends with.
pub fn code(err: &anyhow::Error) -> i32 {
    if err.is::<Unfit>() { UNFIT } else { 1 }
}

fn load() -> anyhow::Result<Ff> {
    for (name, version) in PARTS {
        // SAFETY: what runs when it is loaded only prepares tables. There is no video yet.
        let part =
            unsafe { Library::open(Some(format!("{name}.{version}")), RTLD_NOW | RTLD_GLOBAL) };
        // It stays until the end.
        std::mem::forget(part?);
    }
    // SAFETY: the names are looked up in what was just loaded, which is of the version that the
    // numbers and names in `ff` were made from.
    let av = unsafe { Ff::from_library(Library::this()) }?;
    // SAFETY: they only answer.
    let versions = unsafe {
        [
            av.avutil_version(),
            av.avcodec_version(),
            av.avformat_version(),
        ]
    };
    let wanted = [
        LIBAVUTIL_VERSION_MAJOR,
        LIBAVCODEC_VERSION_MAJOR,
        LIBAVFORMAT_VERSION_MAJOR,
    ];
    ensure!(
        versions.map(|v| v >> 16) == wanted,
        "another version: {versions:?}"
    );
    Ok(av)
}

/// There is no way back.
pub fn lock() -> io::Result<()> {
    porcelain_room::lock(MOST_MEMORY, May::StartThreads)
}

/// The whole program: the line is its input, and the file its output, which it only reads.
pub fn run() -> anyhow::Result<std::convert::Infallible> {
    let line = File::from(io::stdin().as_fd().try_clone_to_owned()?);
    let file = File::from(io::stdout().as_fd().try_clone_to_owned()?);
    // SAFETY: the Viewer opened it under this number, and nothing else here uses it.
    let area = unsafe { OwnedFd::from_raw_fd(AREA) };
    let area = picture::Area::map(area).context("no memory for the pictures")?;
    let av = load().map_err(|err| {
        eprintln!("{err:#}");
        anyhow::Error::new(Unfit)
    })?;
    // Otherwise the first threads look up how many processors there are, to know how many pieces the
    // memory may be split into. Fewer also take less.
    // SAFETY: it only sets a number.
    unsafe { libc::mallopt(libc::M_ARENA_MAX, 4) };
    // Files say when they were made. The time zone would be looked up for that, which isn't possible
    // anymore after this, and it doesn't matter here.
    // SAFETY: there is only one thread.
    unsafe {
        std::env::set_var("TZ", "UTC0");
        tzset();
    }
    lock().context("this isn't locked")?;
    // SAFETY: it only sets a number. What is wrong with a file isn't worth a word.
    unsafe { av.av_log_set_level(AV_LOG_QUIET) };
    Tell::Ready.send(&mut &line)?;
    let done = match Film::open(&av, file, &area) {
        Ok(mut film) => Tell::Open(film.facts)
            .send(&mut &line)
            .and_then(|()| film.serve(&line)),
        Err(fault) => Tell::Not(fault).send(&mut &line),
    };
    if let Err(err) = &done {
        eprintln!("the decoder stopped: {err}");
    }
    // At once: closing things one by one needs what isn't allowed anymore.
    std::process::exit(done.is_err().into());
}

unsafe extern "C" fn read(file: *mut c_void, to: *mut u8, size: c_int) -> c_int {
    // SAFETY: FFmpeg gives this piece of memory for it, and the file is the one it was given.
    let got = unsafe { libc::read(file as usize as c_int, to.cast(), size.max(0) as usize) };
    match got {
        0 => ERROR_END,
        got if got < 0 => -libc::EIO,
        got => got as c_int,
    }
}

unsafe extern "C" fn seek(file: *mut c_void, to: i64, from: c_int) -> i64 {
    let file = file as usize as c_int;
    // SAFETY: they only use the numbers.
    unsafe {
        if from as u32 & AVSEEK_SIZE != 0 {
            let here = libc::lseek(file, 0, libc::SEEK_CUR);
            let end = libc::lseek(file, 0, libc::SEEK_END);
            libc::lseek(file, here, libc::SEEK_SET);
            return end;
        }
        libc::lseek(file, to, from & !(AVSEEK_FORCE as c_int))
    }
}

unsafe extern "C" {
    fn tzset();
}

/// "End of file", as FFmpeg says it.
const ERROR_END: c_int = -i32::from_le_bytes(*b"EOF ");
const NO_TIME: i64 = i64::MIN;

fn times(v: i64, by: AVRational) -> Option<f64> {
    (v != NO_TIME && by.den != 0).then(|| v as f64 * f64::from(by.num) / f64::from(by.den))
}

/// One kind of what is in the file, being decoded.
struct Stream {
    index: c_int,
    decoder: *mut AVCodecContext,
    times: AVRational,
}

/// The program ends with it, and the system takes everything back.
struct Film<'a> {
    av: &'a Ff,
    area: &'a picture::Area,
    facts: Facts,
    format: *mut AVFormatContext,
    video: Stream,
    audio: Option<Stream>,
    packet: *mut AVPacket,
    frame: *mut AVFrame,
    /// The last picture before where to start, in case there is none after it.
    last: *mut AVFrame,
    has_last: Option<f64>,
    scaler: *mut SwsContext,
    mixer: Mixer,

    start: u64,
    from: f64,
    /// Where the clock of the Viewer is, and whether this start was asked for at all.
    now: f64,
    asked: bool,
    /// Whether the file is still where it was opened, and whether where it went has to be looked at.
    fresh: bool,
    checks: bool,
    free: Vec<u32>,
    packets: VecDeque<*mut AVPacket>,
    waiting: usize,
    /// Until where the file was read, by its pictures.
    read_to: f64,
    end_of_file: bool,
    pictures_ended: bool,
    ended: bool,
    /// Where the next picture is, if it doesn't say so, and where the last one that was sent ends.
    next: f64,
    sent_to: f64,
    sent: Option<Instant>,
    sound: VecDeque<(f64, Vec<f32>)>,
    sound_to: f64,
}

/// Brings any sound to two channels and one rate.
#[derive(Default)]
struct Mixer {
    context: Option<*mut SwrContext>,
    /// Rate, format and channels that it was made for.
    of: (c_int, c_int, c_int),
}

fn fails(code: c_int) -> Result<c_int, Fault> {
    if code < 0 {
        Err(Fault::Broken)
    } else {
        Ok(code)
    }
}

impl<'a> Film<'a> {
    fn open(av: &'a Ff, file: File, area: &'a picture::Area) -> Result<Self, Fault> {
        // SAFETY: as FFmpeg's own examples do it. What it gives stays until the program ends.
        unsafe {
            // It is read until the program ends.
            let opaque = file.into_raw_fd() as usize as *mut c_void;
            let mut format = av.avformat_alloc_context();
            let size = 64 << 10;
            let buffer = av.av_malloc(size).cast();
            let io = av.avio_alloc_context(
                buffer,
                size as c_int,
                0,
                opaque,
                Some(read),
                None,
                Some(seek),
            );
            if format.is_null() || io.is_null() {
                return Err(Fault::Broken);
            }
            (*format).pb = io;
            fails(av.avformat_open_input(&mut format, null(), null(), null_mut()))?;
            fails(av.avformat_find_stream_info(format, null_mut()))?;
            let video = Self::stream(av, format, AVMEDIA_TYPE_VIDEO, -1)?;
            let audio = Self::stream(av, format, AVMEDIA_TYPE_AUDIO, video.index).ok();
            let facts = Self::facts(av, format, &video, audio.is_some())?;
            let film = Self {
                av,
                area,
                facts,
                format,
                video,
                audio,
                packet: av.av_packet_alloc(),
                frame: av.av_frame_alloc(),
                last: av.av_frame_alloc(),
                has_last: None,
                scaler: null_mut(),
                mixer: Mixer::default(),
                start: 0,
                from: 0.,
                now: 0.,
                asked: false,
                fresh: true,
                checks: false,
                free: (0..facts.slots() as u32).collect(),
                packets: VecDeque::new(),
                waiting: 0,
                read_to: 0.,
                end_of_file: false,
                pictures_ended: false,
                ended: false,
                next: 0.,
                sent_to: 0.,
                sent: None,
                sound: VecDeque::new(),
                sound_to: 0.,
            };
            Ok(film)
        }
    }

    /// # Safety
    /// The file is open.
    unsafe fn stream(
        av: &Ff,
        format: *mut AVFormatContext,
        kind: AVMediaType,
        beside: c_int,
    ) -> Result<Stream, Fault> {
        // SAFETY: the index is one of the file's.
        unsafe {
            let index = av.av_find_best_stream(format, kind, -1, beside, null_mut(), 0);
            if index < 0 {
                return Err(Fault::Broken);
            }
            let stream = *(*format).streams.add(index as usize);
            // The cover of a song isn't a video.
            if (*stream).disposition as u32 & AV_DISPOSITION_ATTACHED_PIC != 0 {
                return Err(Fault::Broken);
            }
            let about = (*stream).codecpar;
            let codec = av.avcodec_find_decoder((*about).codec_id);
            if codec.is_null() {
                return Err(Fault::Unknown);
            }
            let decoder = av.avcodec_alloc_context3(codec);
            if decoder.is_null() {
                return Err(Fault::Broken);
            }
            fails(av.avcodec_parameters_to_context(decoder, about))?;
            (*decoder).pkt_timebase = (*stream).time_base;
            // As many threads as there are processors.
            (*decoder).thread_count = if kind == AVMEDIA_TYPE_VIDEO { 0 } else { 1 };
            if av.avcodec_open2(decoder, codec, null_mut()) < 0 {
                return Err(Fault::Unknown);
            }
            Ok(Stream {
                index,
                decoder,
                times: (*stream).time_base,
            })
        }
    }

    /// # Safety
    /// The file is open.
    unsafe fn facts(
        av: &Ff,
        format: *mut AVFormatContext,
        video: &Stream,
        has_sound: bool,
    ) -> Result<Facts, Fault> {
        // SAFETY: only looks at what the file said.
        unsafe {
            let stream = *(*format).streams.add(video.index as usize);
            let about = (*stream).codecpar;
            let (width, height) = ((*about).width, (*about).height);
            let depth = {
                let about = av.av_pix_fmt_desc_get((*about).format);
                about.as_ref().map_or(8, |about| about.comp[0].depth)
            };
            let turned = av.av_packet_side_data_get(
                (*about).coded_side_data,
                (*about).nb_coded_side_data,
                AV_PKT_DATA_DISPLAYMATRIX,
            );
            let turned = turned.as_ref().filter(|data| data.size >= 36);
            let turned = turned.map_or(0., |data| -av.av_display_rotation_get(data.data.cast()));
            let turned = if turned.is_finite() { turned } else { 0. };
            let stretch = av.av_guess_sample_aspect_ratio(format, stream, null_mut());
            let stretch = f64::from(stretch.num) / f64::from(stretch.den);
            let rate = av.av_guess_frame_rate(format, stream, null_mut());
            let rate = f64::from(rate.num) / f64::from(rate.den);
            let long = times((*stream).duration, video.times);
            let long = match (*format).duration {
                NO_TIME | 0 => long,
                long => Some(long as f64 / 1e6),
            };
            let facts = Facts {
                width: width.max(0) as u32,
                height: height.max(0) as u32,
                deep: depth > 8,
                turn: ((turned / 90.).round() as i32).rem_euclid(4) as u8,
                stretch: Some(stretch)
                    .filter(|v| (0.1..=10.).contains(v))
                    .unwrap_or(1.),
                long: long.unwrap_or(0.).max(0.),
                rate: Some(rate)
                    .filter(|v| (0.1..=1000.).contains(v))
                    .unwrap_or(25.),
                has_sound,
            };
            match facts.width == 0 || facts.height == 0 {
                true => Err(Fault::Broken),
                false if !facts.is_fair() => Err(Fault::TooLarge),
                false => Ok(facts),
            }
        }
    }

    /// Where the file's own clock starts.
    fn zero(&self) -> f64 {
        // SAFETY: the file is open.
        let start = unsafe { (*self.format).start_time };
        if start == NO_TIME {
            0.
        } else {
            start as f64 / 1e6
        }
    }

    /// Answers until the Viewer is gone. It works as long as there is room for pictures or need for
    /// sound, and sleeps otherwise.
    fn serve(&mut self, line: &File) -> io::Result<()> {
        loop {
            let works = self.asked && !self.ended && (self.wants_picture() || self.wants_sound());
            if hears(line.as_fd(), !works)? {
                match Ask::hear(&mut &*line)? {
                    None => return Ok(()),
                    Some(Ask::Free(slot)) => {
                        if (slot as usize) < self.facts.slots() && !self.free.contains(&slot) {
                            self.free.push(slot);
                        }
                    }
                    Some(Ask::Now { start, at }) if start == self.start => {
                        self.now = at;
                        self.hurry();
                    }
                    Some(Ask::Now { .. }) => {}
                    Some(Ask::From { start, at }) => self.go(start, at.max(0.)),
                }
                // All that was said first: only the last start counts.
                continue;
            }
            if works {
                self.work(line)?;
            }
        }
    }

    fn wants_picture(&self) -> bool {
        !self.pictures_ended && !self.free.is_empty()
    }

    fn wants_sound(&self) -> bool {
        self.audio.is_some() && !self.sound_ended() && self.sound_to < self.now + AHEAD
    }

    fn sound_ended(&self) -> bool {
        self.end_of_file && self.sound.is_empty() && self.sound_to >= self.end()
    }

    /// Where the video ends, as far as it is known.
    fn end(&self) -> f64 {
        self.sent_to.max(self.read_to).max(self.from)
    }

    /// Leaves pictures out when the computer can't keep up, before they are even decoded.
    fn hurry(&mut self) {
        let late = self.sent.is_some() && self.now - self.next > 2. * LATE;
        let what = if late {
            AVDISCARD_NONREF
        } else {
            AVDISCARD_DEFAULT
        };
        // SAFETY: it may be changed at any time between two packets.
        unsafe { (*self.video.decoder).skip_frame = what };
    }

    fn go(&mut self, start: u64, at: f64) {
        let at = if self.facts.long > 0. {
            at.min(self.facts.long)
        } else {
            at
        };
        (self.start, self.from, self.now) = (start, at, at);
        self.asked = true;
        self.checks = !self.fresh || at > 0.;
        if self.checks {
            self.forget();
            let to = ((at + self.zero()) * 1e6) as i64;
            // SAFETY: the file is open, and what was decoded from elsewhere is forgotten.
            unsafe {
                if self
                    .av
                    .avformat_seek_file(self.format, -1, i64::MIN, to, to, 0)
                    < 0
                {
                    let back = AVSEEK_FLAG_BACKWARD as c_int;
                    if self.av.av_seek_frame(self.format, -1, to, back) < 0 {
                        self.rewind();
                    }
                }
            }
        }
        self.fresh = false;
        self.has_last = None;
        self.waiting = 0;
        self.read_to = 0.;
        (self.end_of_file, self.pictures_ended, self.ended) = (false, false, false);
        self.next = at;
        self.sent_to = 0.;
        self.sent = None;
        self.sound.clear();
        self.sound_to = at;
        self.mixer.reset(self.av);
    }

    /// Drops what was read and not used yet.
    fn forget(&mut self) {
        self.waiting = 0;
        // SAFETY: they are ours, and the decoders are open.
        unsafe {
            for mut packet in self.packets.drain(..) {
                self.av.av_packet_free(&mut packet);
            }
            self.av.avcodec_flush_buffers(self.video.decoder);
            if let Some(audio) = &self.audio {
                self.av.avcodec_flush_buffers(audio.decoder);
            }
            self.av.av_frame_unref(self.last);
            (*self.video.decoder).skip_frame = AVDISCARD_DEFAULT;
        }
    }

    /// To the first byte. From there every second can be reached, only not at once.
    fn rewind(&mut self) {
        self.forget();
        self.sound.clear();
        self.read_to = 0.;
        // SAFETY: the file is open.
        unsafe {
            self.av
                .av_seek_frame(self.format, -1, 0, AVSEEK_FLAG_BYTE as c_int);
        }
    }

    /// One step: a picture, a piece of sound, or a piece of the file.
    fn work(&mut self, line: &File) -> io::Result<()> {
        if self.wants_sound() && self.send_sound(line)? {
            return Ok(());
        }
        if self.wants_picture() {
            match self.receive() {
                Got::Picture => return self.picture(line),
                Got::End => {
                    self.pictures_ended = true;
                    if self.sent.is_none()
                        && let Some(at) = self.has_last
                    {
                        std::mem::swap(&mut self.frame, &mut self.last);
                        self.send_picture(line, at)?;
                    }
                }
                Got::Hungry => {
                    if let Some(mut packet) = self.packets.pop_front() {
                        // SAFETY: it is one of ours, and given back after it was read.
                        unsafe {
                            self.waiting -= (*packet).size.max(0) as usize;
                            self.av.avcodec_send_packet(self.video.decoder, packet);
                            self.av.av_packet_free(&mut packet);
                        }
                        return Ok(());
                    }
                    if self.end_of_file {
                        // SAFETY: nothing means that there is no more.
                        unsafe { self.av.avcodec_send_packet(self.video.decoder, null()) };
                        return Ok(());
                    }
                }
            }
        }
        if !self.end_of_file && self.waiting < MOST_PACKETS {
            self.read();
        }
        let sound_ended = self.audio.is_none() || self.sound_ended();
        if self.pictures_ended && self.end_of_file && sound_ended && !self.ended {
            self.ended = true;
            let (start, at) = (self.start, self.end());
            Tell::End { start, at }.send(&mut &*line)?;
        }
        Ok(())
    }

    /// The next piece of the file.
    fn read(&mut self) {
        // SAFETY: as FFmpeg's own examples do it.
        unsafe {
            if self.av.av_read_frame(self.format, self.packet) < 0 {
                self.end_of_file = true;
                if self.audio.is_some() {
                    self.hear(null());
                }
                return;
            }
            let of = (*self.packet).stream_index;
            if of == self.video.index {
                let at = [(*self.packet).dts, (*self.packet).pts];
                let at = at.into_iter().find_map(|at| times(at, self.video.times));
                if let Some(at) = at.map(|at| at - self.zero()) {
                    // Some files have no list of what is where, and it went too far.
                    if std::mem::take(&mut self.checks) && at > self.from + 1. / self.facts.rate {
                        self.av.av_packet_unref(self.packet);
                        return self.rewind();
                    }
                    self.read_to = self.read_to.max(at);
                }
                let mut kept = self.av.av_packet_alloc();
                if kept.is_null() {
                    self.end_of_file = true;
                } else {
                    self.av.av_packet_move_ref(kept, self.packet);
                    if self.pictures_ended {
                        self.av.av_packet_free(&mut kept);
                    } else {
                        self.waiting += (*kept).size.max(0) as usize;
                        self.packets.push_back(kept);
                    }
                }
            } else if self.audio.as_ref().is_some_and(|audio| audio.index == of) {
                self.hear(self.packet);
            }
            self.av.av_packet_unref(self.packet);
        }
    }

    // ---- Pictures

    fn receive(&mut self) -> Got {
        // SAFETY: the decoder is open, and the frame is ours.
        match unsafe {
            self.av
                .avcodec_receive_frame(self.video.decoder, self.frame)
        } {
            0 => Got::Picture,
            ERROR_END => Got::End,
            // Also what was broken: the next piece may be whole again.
            _ => Got::Hungry,
        }
    }

    fn picture(&mut self, line: &File) -> io::Result<()> {
        let each = 1. / self.facts.rate;
        // SAFETY: a frame that was just filled.
        let at = unsafe { times((*self.frame).best_effort_timestamp, self.video.times) };
        let at = at.map_or(self.next, |at| at - self.zero());
        self.next = at + each;
        // What is before the start was only needed to get there.
        if at + each * 0.5 < self.from {
            self.has_last = Some(at);
            std::mem::swap(&mut self.frame, &mut self.last);
            return Ok(());
        }
        let late = self.now - at > LATE;
        if late && self.sent.is_some_and(|sent| sent.elapsed() < STILL) {
            self.sent_to = self.sent_to.max(at + each);
            return Ok(());
        }
        self.send_picture(line, at)
    }

    fn send_picture(&mut self, line: &File, at: f64) -> io::Result<()> {
        let Some(slot) = self.free.pop() else {
            return Ok(());
        };
        let Some(look) = self.copy(slot) else {
            self.free.push(slot);
            return Ok(());
        };
        self.sent = Some(Instant::now());
        self.sent_to = self.sent_to.max(at + 1. / self.facts.rate);
        let start = self.start;
        let tell = Tell::Picture {
            start,
            slot,
            look,
            at,
        };
        tell.send(&mut &*line)
    }

    /// Puts the frame into the memory that the Viewer sees.
    fn copy(&mut self, slot: u32) -> Option<Look> {
        let facts = self.facts;
        let to = self.area.slot(&facts, slot as usize);
        let each = if facts.deep { 2 } else { 1 };
        let planes = facts.planes();
        let (half, half_high) = facts.half();
        let sizes = [
            (facts.width as usize * each, facts.height as usize),
            (half as usize * each, half_high as usize),
            (half as usize * each, half_high as usize),
        ];
        // SAFETY: the frame was just filled, and says itself how long its lines are. The memory has
        // room for the three parts, whose sizes `facts` knows.
        unsafe {
            let mut at = to;
            let to = planes.map(|size| {
                let here = at;
                at = at.add(size);
                here
            });
            let frame = &*self.frame;
            if frame.width < 1 || frame.height < 1 || frame.data[0].is_null() {
                return None;
            }
            let mut look = look(frame);
            let wanted = if facts.deep {
                AV_PIX_FMT_YUV420P10LE
            } else {
                AV_PIX_FMT_YUV420P
            };
            let same = frame.format == wanted
                || frame.format == AV_PIX_FMT_YUVJ420P && wanted == AV_PIX_FMT_YUV420P;
            let whole = (frame.width as u32, frame.height as u32) == (facts.width, facts.height);
            if same && whole && frame.linesize[..3].iter().all(|size| *size > 0) {
                for i in 0..3 {
                    let (wide, high) = sizes[i];
                    let step = frame.linesize[i] as usize;
                    if step < wide || frame.data[i].is_null() {
                        return None;
                    }
                    for row in 0..high {
                        let from = frame.data[i].add(row * step);
                        from.copy_to_nonoverlapping(to[i].add(row * wide), wide);
                    }
                }
                return Some(look);
            }
            let about = self.av.av_pix_fmt_desc_get(frame.format).as_ref()?;
            self.scaler = self.av.sws_getCachedContext(
                self.scaler,
                frame.width,
                frame.height,
                frame.format,
                facts.width as c_int,
                facts.height as c_int,
                wanted,
                SWS_BILINEAR as c_int,
                null_mut(),
                null_mut(),
                null(),
            );
            if self.scaler.is_null() {
                return None;
            }
            let steps = sizes.map(|(wide, _)| wide as c_int);
            let to = [to[0], to[1], to[2], null_mut()];
            let steps = [steps[0], steps[1], steps[2], 0];
            let done = self.av.sws_scale(
                self.scaler,
                frame.data.as_ptr().cast(),
                frame.linesize.as_ptr(),
                0,
                frame.height,
                to.as_ptr(),
                steps.as_ptr(),
            );
            // It mixes red, green and blue the old way, and brings those that say that they use all
            // numbers by their name to fewer.
            const RGB: u64 = 1 << 5;
            let name = CStr::from_ptr(about.name).to_bytes();
            if about.flags & RGB != 0 {
                (look.matrix, look.full) = (Matrix::Bt601, false);
            } else if name.starts_with(b"yuvj") {
                look.full = false;
            }
            (done > 0).then_some(look)
        }
    }

    // ---- Sound

    /// Decodes a piece of sound, or nothing for what is left.
    ///
    /// # Safety
    /// The packet is one of this file's, or null.
    unsafe fn hear(&mut self, packet: *const AVPacket) {
        let Some(audio) = &self.audio else { return };
        let (decoder, by) = (audio.decoder, audio.times);
        let zero = self.zero();
        // SAFETY: the frame isn't used otherwise: pictures are sent before this is called again.
        unsafe {
            self.av.avcodec_send_packet(decoder, packet);
            while self.av.avcodec_receive_frame(decoder, self.frame) == 0 {
                let at = times((*self.frame).best_effort_timestamp, by).map(|at| at - zero);
                let after = |(at, sound): &(f64, Vec<f32>)| at + long(sound);
                let at = at.or_else(|| self.sound.back().map(after));
                let at = at.unwrap_or(self.sound_to);
                if let Some(sound) = self.mixer.mix(self.av, &*self.frame) {
                    self.sound.push_back((at, sound));
                }
            }
        }
    }

    /// Sends what comes next. If there is none, silence. False if the file has to be read first.
    fn send_sound(&mut self, line: &File) -> io::Result<bool> {
        let start = self.start;
        loop {
            let Some((at, sound)) = self.sound.front_mut() else {
                let full = self.waiting >= MOST_PACKETS;
                if !full && !self.end_of_file && self.read_to <= self.sound_to + SILENT {
                    return Ok(false);
                }
                let until = if self.end_of_file {
                    self.end()
                } else if full {
                    self.sound_to + 0.1
                } else {
                    self.read_to - SILENT
                };
                return self.send_silence(line, until - self.sound_to);
            };
            let missing = *at - self.sound_to;
            if missing > 0.02 {
                return self.send_silence(line, missing);
            }
            // What was before the start, or what was already sent.
            let early = ((-missing).max(0.) * f64::from(RATE)) as usize * 2;
            let mut sound = if early > (RATE / 50) as usize * 2 || self.sound_to == self.from {
                sound.split_off(early.min(sound.len()))
            } else {
                std::mem::take(sound)
            };
            self.sound.pop_front();
            if sound.is_empty() {
                continue;
            }
            // Not more than a second at once.
            if sound.len() > RATE as usize * 2 {
                let rest = sound.split_off(RATE as usize * 2);
                self.sound.push_front((self.sound_to + 1., rest));
            }
            let at = self.sound_to;
            self.sound_to += long(&sound);
            Tell::Sound { start, at, sound }.send(&mut &*line)?;
            return Ok(true);
        }
    }

    fn send_silence(&mut self, line: &File, long: f64) -> io::Result<bool> {
        let count = (long.clamp(0., 0.1) * f64::from(RATE)).ceil() as usize;
        if count == 0 {
            // Nothing is missing: the end was reached.
            self.sound_to = self.sound_to.max(self.end());
            return Ok(true);
        }
        let (start, at) = (self.start, self.sound_to);
        self.sound_to += count as f64 / f64::from(RATE);
        let sound = vec![0.; count * 2];
        Tell::Sound { start, at, sound }.send(&mut &*line)?;
        Ok(true)
    }
}

enum Got {
    Picture,
    /// It needs more of the file.
    Hungry,
    End,
}

fn long(sound: &[f32]) -> f64 {
    sound.len() as f64 / 2. / f64::from(RATE)
}

impl Mixer {
    fn reset(&mut self, av: &Ff) {
        if let Some(mut context) = self.context.take() {
            // SAFETY: it is ours.
            unsafe { av.swr_free(&mut context) };
        }
    }

    /// # Safety
    /// The frame was just filled with sound.
    unsafe fn mix(&mut self, av: &Ff, frame: &AVFrame) -> Option<Vec<f32>> {
        let of = (frame.sample_rate, frame.format, frame.ch_layout.nb_channels);
        if self.of != of {
            self.reset(av);
        }
        if frame.nb_samples < 1 || frame.sample_rate < 1 || frame.nb_samples > 1 << 20 {
            return None;
        }
        // SAFETY: the frame says itself how much there is, and the new memory how much fits.
        unsafe {
            let context = match self.context {
                Some(context) => context,
                None => {
                    let mut both: AVChannelLayout = std::mem::zeroed();
                    av.av_channel_layout_default(&mut both, 2);
                    let mut context = null_mut();
                    let made = av.swr_alloc_set_opts2(
                        &mut context,
                        &both,
                        AV_SAMPLE_FMT_FLT,
                        RATE as c_int,
                        &frame.ch_layout,
                        frame.format,
                        frame.sample_rate,
                        0,
                        null_mut(),
                    );
                    if made < 0 || av.swr_init(context) < 0 {
                        return None;
                    }
                    (self.context, self.of) = (Some(context), of);
                    context
                }
            };
            let many = frame.nb_samples as u64 * u64::from(RATE) / frame.sample_rate as u64;
            let room = many as usize + 512;
            let mut sound = vec![0f32; room * 2];
            let to = [sound.as_mut_ptr().cast::<u8>()];
            let got = av.swr_convert(
                context,
                to.as_ptr().cast_mut().cast(),
                room as c_int,
                frame.extended_data.cast(),
                frame.nb_samples,
            );
            sound.truncate(got.max(0) as usize * 2);
            (!sound.is_empty()).then_some(sound)
        }
    }
}

fn look(frame: &AVFrame) -> Look {
    let matrix = match frame.colorspace {
        AVCOL_SPC_BT709 => Matrix::Bt709,
        AVCOL_SPC_BT2020_NCL | AVCOL_SPC_BT2020_CL => Matrix::Bt2020,
        AVCOL_SPC_BT470BG | AVCOL_SPC_SMPTE170M | AVCOL_SPC_FCC => Matrix::Bt601,
        // Not said: small ones are old.
        _ if frame.height < 720 => Matrix::Bt601,
        _ => Matrix::Bt709,
    };
    Look {
        matrix,
        light: match frame.color_trc {
            AVCOL_TRC_SMPTE2084 => Light::Pq,
            AVCOL_TRC_ARIB_STD_B67 => Light::Hlg,
            _ => Light::Usual,
        },
        full: frame.color_range == AVCOL_RANGE_JPEG || frame.format == AV_PIX_FMT_YUVJ420P,
        wide: frame.color_primaries == AVCOL_PRI_BT2020,
    }
}

/// Whether the Viewer said something, or is gone. Can wait until it does.
fn hears(line: BorrowedFd<'_>, waits: bool) -> io::Result<bool> {
    let mut one = libc::pollfd {
        fd: line.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    let until = if waits { null() } else { &raw const now };
    // SAFETY: one of them, and the time, live until it is done.
    match unsafe { libc::ppoll(&mut one, 1, until, null()) } {
        -1 if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => Ok(false),
        -1 => Err(io::Error::last_os_error()),
        some => Ok(some > 0),
    }
}

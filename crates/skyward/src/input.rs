use anyhow::{anyhow, Context, Result};
use evdev::raw_stream::RawDevice;
use evdev::{AbsoluteAxisCode, EventSummary, InputEvent, KeyCode, PropType, RelativeAxisCode, SynchronizationCode};
use skyward_config::Write;
use skyward_sys::sleep::Wakeful;
use skyward_ui::app::{Board, Key, Touch, MOUSE_FINGER};
use skyward_ui::slots::Slots;
use std::collections::HashSet;
use std::ffi::CString;
use std::fs;
use std::io::{self, ErrorKind};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::PathBuf;

pub enum Event {
    /// A touch and when the panel reported it, on [`monotonic_ms`]'s clock.
    Touch(Touch, u64),
    /// A button going down, or coming back up.
    Key(Key, bool),
    /// Where a mouse's pointer is now; none once the mouse is taken out.
    Pointer(Option<(f32, f32)>),
    /// A mouse's wheel turned this many notches up, or down below zero.
    Wheel(i32),
    /// A key of a keyboard going down (again, held), or coming back up.
    Board(Board, bool),
}

/// Milliseconds on the monotonic clock, which the touch panel stamps its
/// events with.
pub fn monotonic_ms() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    assert_eq!(rc, 0, "read the monotonic clock");
    ts.tv_sec as u64 * 1000 + ts.tv_nsec as u64 / 1_000_000
}

fn set_nonblocking(fd: RawFd) -> io::Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

const KEYS: [KeyCode; 4] = [KeyCode::KEY_POWER, KeyCode::KEY_VOLUMEUP, KeyCode::KEY_VOLUMEDOWN, KeyCode::KEY_BACK];

fn key_of(code: KeyCode) -> Option<Key> {
    match code {
        KeyCode::KEY_POWER => Some(Key::Power),
        KeyCode::KEY_VOLUMEUP => Some(Key::VolumeUp),
        KeyCode::KEY_VOLUMEDOWN => Some(Key::VolumeDown),
        KeyCode::KEY_BACK => Some(Key::Back),
        _ => None,
    }
}

/// A device read failed because it was unplugged.
fn gone(e: &io::Error) -> bool {
    e.raw_os_error() == Some(libc::ENODEV)
}

/// Each slot's value of a multitouch axis. The kernel keeps multitouch
/// values per slot, apart from the axis state the ABS queries return, and
/// hands them out through EVIOCGMTSLOTS: the axis code, then one value per
/// slot.
fn slot_values(dev: &RawDevice, axis: AbsoluteAxisCode, slots: usize) -> io::Result<Vec<i32>> {
    let mut buf = vec![0i32; 1 + slots];
    buf[0] = i32::from(axis.0);
    // _IOC(_IOC_READ, 'E', 0x0a, size)
    let request = (2u32 << 30) | (((buf.len() * 4) as u32) << 16) | (u32::from(b'E') << 8) | 0x0a;
    if unsafe { libc::ioctl(dev.as_raw_fd(), request as _, buf.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(buf.split_off(1))
}

/// The direct-touch panel: every finger it follows, each in a slot of its
/// own (multitouch protocol B).
struct Panel {
    dev: RawDevice,
    path: PathBuf,
    x_range: (i32, i32),
    y_range: (i32, i32),
    slots: Slots,
    /// The kernel dropped events that were not read in time; what arrives
    /// up to the next report is incomplete.
    dropped: bool,
}

impl Panel {
    fn new(path: PathBuf, dev: RawDevice) -> Result<Self> {
        let mut x_range = None;
        let mut y_range = None;
        let mut slots = 1;
        for (axis, info) in dev.get_absinfo().context("read touch axis ranges")? {
            match axis {
                AbsoluteAxisCode::ABS_MT_POSITION_X => x_range = Some((info.minimum(), info.maximum())),
                AbsoluteAxisCode::ABS_MT_POSITION_Y => y_range = Some((info.minimum(), info.maximum())),
                AbsoluteAxisCode::ABS_MT_SLOT => slots = info.maximum() as usize + 1,
                _ => {}
            }
        }
        let x_range = x_range.ok_or_else(|| anyhow!("touch panel reports no X range"))?;
        let y_range = y_range.ok_or_else(|| anyhow!("touch panel reports no Y range"))?;
        // Stamp events with the clock the UI keeps time by: how fast a
        // finger moved when it lifted is measured from these stamps.
        // EVIOCSCLOCKID: _IOW('E', 0xa0, int)
        let request = (1u32 << 30) | (4u32 << 16) | (u32::from(b'E') << 8) | 0xa0;
        let clock: libc::c_int = libc::CLOCK_MONOTONIC;
        if unsafe { libc::ioctl(dev.as_raw_fd(), request as _, &clock) } < 0 {
            return Err(io::Error::last_os_error()).context("stamp touch events with the monotonic clock");
        }
        set_nonblocking(dev.as_raw_fd()).context("make touch non-blocking")?;
        let mut panel = Panel { dev, path, x_range, y_range, slots: Slots::new(slots), dropped: false };
        // The kernel drops a position equal to the one a slot already holds,
        // so a touch landing where the last one lifted carries no position;
        // start from what the panel holds now.
        panel.resync().context("read the touch state")?;
        eprintln!("touch {:?}: x {:?} y {:?}, {slots} slots, slot 0 at {:?}", panel.dev.name().unwrap_or("?"), x_range, y_range, panel.slots.at(0));
        Ok(panel)
    }

    /// Read the current slot and every slot's finger back from the panel.
    fn resync(&mut self) -> io::Result<()> {
        let count = self.slots.count();
        let current = self.dev.get_abs_state()?[usize::from(AbsoluteAxisCode::ABS_MT_SLOT.0)].value as usize;
        let contacts = slot_values(&self.dev, AbsoluteAxisCode::ABS_MT_TRACKING_ID, count)?;
        let xs = slot_values(&self.dev, AbsoluteAxisCode::ABS_MT_POSITION_X, count)?;
        let ys = slot_values(&self.dev, AbsoluteAxisCode::ABS_MT_POSITION_Y, count)?;
        self.slots.restore(current, &contacts, &xs, &ys);
        Ok(())
    }

    fn read(&mut self, w: f32, h: f32, out: &mut Vec<Event>) -> io::Result<()> {
        let events: Vec<InputEvent> = match self.dev.fetch_events() {
            Ok(events) => events.collect(),
            Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(()),
            Err(e) => return Err(e),
        };
        for e in events {
            match e.destructure() {
                // Skip to the next report and read the state back there.
                EventSummary::Synchronization(_, SynchronizationCode::SYN_DROPPED, _) => self.dropped = true,
                EventSummary::Synchronization(_, SynchronizationCode::SYN_REPORT, _) => {
                    if std::mem::take(&mut self.dropped) {
                        self.resync()?;
                    }
                    let time = e.as_ref().time;
                    let at = time.tv_sec as u64 * 1000 + time.tv_usec as u64 / 1000;
                    let span = |r: (i32, i32)| (r.1 - r.0).max(1) as f32;
                    let (x_range, y_range) = (self.x_range, self.y_range);
                    let place = |x: i32, y: i32| ((x - x_range.0) as f32 / span(x_range) * w, (y - y_range.0) as f32 / span(y_range) * h);
                    out.extend(self.slots.report(place).into_iter().map(|touch| Event::Touch(touch, at)));
                }
                _ if self.dropped => {}
                EventSummary::AbsoluteAxis(_, AbsoluteAxisCode::ABS_MT_SLOT, v) => self.slots.select(v as usize),
                EventSummary::AbsoluteAxis(_, AbsoluteAxisCode::ABS_MT_TRACKING_ID, v) => self.slots.contact(v),
                EventSummary::AbsoluteAxis(_, AbsoluteAxisCode::ABS_MT_POSITION_X, v) => self.slots.x(v),
                EventSummary::AbsoluteAxis(_, AbsoluteAxisCode::ABS_MT_POSITION_Y, v) => self.slots.y(v),
                _ => {}
            }
        }
        Ok(())
    }
}

/// How far the pointer goes for each count a mouse reports.
const POINTER_SPEED: f32 = 1.6;

/// A mouse: its pointer on the screen, and the left button as a finger
/// there; the right button goes back.
struct Mouse {
    dev: RawDevice,
    path: PathBuf,
    at: (f32, f32),
    pressed: bool,
}

impl Mouse {
    fn read(&mut self, w: f32, h: f32, out: &mut Vec<Event>) -> io::Result<()> {
        let events: Vec<InputEvent> = match self.dev.fetch_events() {
            Ok(events) => events.collect(),
            Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(()),
            Err(e) => return Err(e),
        };
        let mut moved = false;
        for e in events {
            match e.destructure() {
                EventSummary::RelativeAxis(_, RelativeAxisCode::REL_X, v) => {
                    self.at.0 = (self.at.0 + v as f32 * POINTER_SPEED).clamp(0.0, w - 1.0);
                    moved = true;
                }
                EventSummary::RelativeAxis(_, RelativeAxisCode::REL_Y, v) => {
                    self.at.1 = (self.at.1 + v as f32 * POINTER_SPEED).clamp(0.0, h - 1.0);
                    moved = true;
                }
                EventSummary::RelativeAxis(_, RelativeAxisCode::REL_WHEEL, v) if v != 0 => out.push(Event::Wheel(v)),
                EventSummary::Synchronization(_, SynchronizationCode::SYN_REPORT, _) if std::mem::take(&mut moved) => {
                    out.push(Event::Pointer(Some(self.at)));
                    if self.pressed {
                        out.push(Event::Touch(Touch::Move(MOUSE_FINGER, self.at.0, self.at.1), monotonic_ms()));
                    }
                }
                EventSummary::Key(_, KeyCode::BTN_LEFT, v @ (0 | 1)) => {
                    let down = v == 1;
                    if down != self.pressed {
                        self.pressed = down;
                        let touch = if down { Touch::Down(MOUSE_FINGER, self.at.0, self.at.1) } else { Touch::Up(MOUSE_FINGER) };
                        out.push(Event::Touch(touch, monotonic_ms()));
                    }
                }
                EventSummary::Key(_, KeyCode::BTN_RIGHT, v @ (0 | 1)) => out.push(Event::Key(Key::Back, v == 1)),
                _ => {}
            }
        }
        Ok(())
    }

    /// What goes with the mouse as it is taken out: a button held lets go.
    fn gone(&mut self, out: &mut Vec<Event>) {
        if std::mem::take(&mut self.pressed) {
            out.push(Event::Touch(Touch::Up(MOUSE_FINGER), monotonic_ms()));
        }
    }
}

/// A keyboard, with what its modifier keys hold.
struct Keyboard {
    dev: RawDevice,
    path: PathBuf,
    shift: bool,
    ctrl: bool,
    caps: bool,
}

impl Keyboard {
    fn read(&mut self, out: &mut Vec<Event>) -> io::Result<()> {
        let events: Vec<InputEvent> = match self.dev.fetch_events() {
            Ok(events) => events.collect(),
            Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(()),
            Err(e) => return Err(e),
        };
        for e in events {
            let EventSummary::Key(_, code, value) = e.destructure() else { continue };
            let down = value != 0;
            match code {
                KeyCode::KEY_LEFTSHIFT | KeyCode::KEY_RIGHTSHIFT => self.shift = down,
                KeyCode::KEY_LEFTCTRL | KeyCode::KEY_RIGHTCTRL => self.ctrl = down,
                KeyCode::KEY_CAPSLOCK if value == 1 => self.caps = !self.caps,
                _ => {
                    let Some(key) = board_key(code, self.shift, self.caps, self.ctrl) else { continue };
                    // A key held types again as the kernel repeats it; the
                    // keys that move the light time their own repeats.
                    let repeats = matches!(key, Board::Char(_) | Board::Backspace);
                    if value != 2 || repeats {
                        out.push(Event::Board(key, down));
                    }
                }
            }
        }
        Ok(())
    }
}

/// The key of a US keyboard `code` is, with Shift, Caps Lock and Ctrl as
/// they stand.
fn board_key(code: KeyCode, shift: bool, caps: bool, ctrl: bool) -> Option<Board> {
    let key = match code {
        KeyCode::KEY_BACKSPACE => Board::Backspace,
        KeyCode::KEY_ENTER | KeyCode::KEY_KPENTER => Board::Enter,
        KeyCode::KEY_TAB => Board::Tab,
        KeyCode::KEY_ESC => Board::Esc,
        KeyCode::KEY_UP => Board::Up,
        KeyCode::KEY_DOWN => Board::Down,
        KeyCode::KEY_LEFT => Board::Left,
        KeyCode::KEY_RIGHT => Board::Right,
        _ => {
            let (plain, shifted) = board_chars(code)?;
            let letter = plain.is_ascii_lowercase();
            let c = match (letter, shift, caps) {
                (true, s, c) if s != c => shifted,
                (true, ..) => plain,
                (false, true, _) => shifted,
                (false, false, _) => plain,
            };
            return Some(if ctrl { Board::Ctrl(plain) } else { Board::Char(c) });
        }
    };
    Some(key)
}

/// What a key of a US keyboard types, without Shift and with it.
fn board_chars(code: KeyCode) -> Option<(char, char)> {
    const LETTERS: [(KeyCode, char); 26] = [
        (KeyCode::KEY_A, 'a'), (KeyCode::KEY_B, 'b'), (KeyCode::KEY_C, 'c'), (KeyCode::KEY_D, 'd'),
        (KeyCode::KEY_E, 'e'), (KeyCode::KEY_F, 'f'), (KeyCode::KEY_G, 'g'), (KeyCode::KEY_H, 'h'),
        (KeyCode::KEY_I, 'i'), (KeyCode::KEY_J, 'j'), (KeyCode::KEY_K, 'k'), (KeyCode::KEY_L, 'l'),
        (KeyCode::KEY_M, 'm'), (KeyCode::KEY_N, 'n'), (KeyCode::KEY_O, 'o'), (KeyCode::KEY_P, 'p'),
        (KeyCode::KEY_Q, 'q'), (KeyCode::KEY_R, 'r'), (KeyCode::KEY_S, 's'), (KeyCode::KEY_T, 't'),
        (KeyCode::KEY_U, 'u'), (KeyCode::KEY_V, 'v'), (KeyCode::KEY_W, 'w'), (KeyCode::KEY_X, 'x'),
        (KeyCode::KEY_Y, 'y'), (KeyCode::KEY_Z, 'z'),
    ];
    const OTHERS: [(KeyCode, char, char); 22] = [
        (KeyCode::KEY_1, '1', '!'), (KeyCode::KEY_2, '2', '@'), (KeyCode::KEY_3, '3', '#'),
        (KeyCode::KEY_4, '4', '$'), (KeyCode::KEY_5, '5', '%'), (KeyCode::KEY_6, '6', '^'),
        (KeyCode::KEY_7, '7', '&'), (KeyCode::KEY_8, '8', '*'), (KeyCode::KEY_9, '9', '('),
        (KeyCode::KEY_0, '0', ')'), (KeyCode::KEY_MINUS, '-', '_'), (KeyCode::KEY_EQUAL, '=', '+'),
        (KeyCode::KEY_LEFTBRACE, '[', '{'), (KeyCode::KEY_RIGHTBRACE, ']', '}'),
        (KeyCode::KEY_BACKSLASH, '\\', '|'), (KeyCode::KEY_SEMICOLON, ';', ':'),
        (KeyCode::KEY_APOSTROPHE, '\'', '"'), (KeyCode::KEY_GRAVE, '`', '~'),
        (KeyCode::KEY_COMMA, ',', '<'), (KeyCode::KEY_DOT, '.', '>'), (KeyCode::KEY_SLASH, '/', '?'),
        (KeyCode::KEY_SPACE, ' ', ' '),
    ];
    if let Some(&(_, c)) = LETTERS.iter().find(|(k, _)| *k == code) {
        return Some((c, c.to_ascii_uppercase()));
    }
    OTHERS.iter().find(|(k, ..)| *k == code).map(|&(_, plain, shifted)| (plain, shifted))
}

/// The touchscreen and the hardware buttons. /dev/input is watched, so a
/// device that shows up later, such as a touch panel whose driver module
/// loads after the UI starts, is picked up when it appears.
pub struct Inputs {
    watch: OwnedFd,
    /// The watch and every device taken in: a touch or a key press keeps
    /// the phone awake until it is read.
    wakeful: Wakeful,
    panel: Option<Panel>,
    buttons: Vec<(PathBuf, RawDevice)>,
    mice: Vec<Mouse>,
    keyboards: Vec<Keyboard>,
    seen: HashSet<PathBuf>,
    /// What the touchscreen is told each time its panel is taken in.
    touch_writes: Vec<Write>,
    w: f32,
    h: f32,
    /// A mouse came in whose pointer is to be shown.
    shown_pointer: bool,
}

impl Inputs {
    pub fn open(w: u32, h: u32, touch_writes: Vec<Write>) -> Result<Self> {
        let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error()).context("create inotify instance");
        }
        let watch = unsafe { OwnedFd::from_raw_fd(fd) };
        let dir = CString::new("/dev/input")?;
        // IN_ATTRIB too: ueventd sets a node's owner and mode right after
        // creating it, and the node may only open once that is done.
        if unsafe { libc::inotify_add_watch(fd, dir.as_ptr(), libc::IN_CREATE | libc::IN_ATTRIB) } < 0 {
            return Err(io::Error::last_os_error()).context("watch /dev/input");
        }
        let wakeful = Wakeful::new()?;
        wakeful.add(fd)?;
        let mut inputs = Inputs {
            watch,
            wakeful,
            panel: None,
            buttons: Vec::new(),
            mice: Vec::new(),
            keyboards: Vec::new(),
            seen: HashSet::new(),
            touch_writes,
            w: w as f32,
            h: h as f32,
            shown_pointer: false,
        };
        inputs.scan()?;
        if inputs.panel.is_none() {
            eprintln!("no touch panel yet; waiting for one to appear under /dev/input");
        }
        Ok(inputs)
    }

    /// Take in the devices under /dev/input not seen before: the first
    /// direct multitouch device as the panel, and every device with a
    /// power, volume or back key as buttons. A panel taken in is told what
    /// the device description writes to the touchscreen.
    fn scan(&mut self) -> Result<()> {
        for (path, dev) in evdev::raw_stream::enumerate() {
            if !self.seen.insert(path.clone()) {
                continue;
            }
            let direct = dev.properties().contains(PropType::DIRECT);
            let mt = dev
                .supported_absolute_axes()
                .is_some_and(|a| a.contains(AbsoluteAxisCode::ABS_MT_POSITION_X) && a.contains(AbsoluteAxisCode::ABS_MT_POSITION_Y));
            let keys = dev.supported_keys().is_some_and(|k| KEYS.iter().any(|c| k.contains(*c)));
            let mouse = !direct
                && dev.supported_relative_axes().is_some_and(|r| r.contains(RelativeAxisCode::REL_X) && r.contains(RelativeAxisCode::REL_Y))
                && dev.supported_keys().is_some_and(|k| k.contains(KeyCode::BTN_LEFT));
            let keyboard = dev.supported_keys().is_some_and(|k| k.contains(KeyCode::KEY_A) && k.contains(KeyCode::KEY_ENTER));
            eprintln!(
                "input {}: {:?} direct={direct} multitouch={mt} keys={keys} mouse={mouse} keyboard={keyboard}",
                path.display(),
                dev.name().unwrap_or("?")
            );
            if direct && mt && self.panel.is_none() {
                self.wakeful.add(dev.as_raw_fd())?;
                self.panel = Some(Panel::new(path, dev)?);
                for w in &self.touch_writes {
                    fs::write(&w.path, &w.value).with_context(|| format!("write {} to {}", w.value, w.path))?;
                    skyward_sys::kmsg(&format!("wrote {} to {} for the touchscreen", w.value, w.path))?;
                }
            } else if mouse || keyboard {
                set_nonblocking(dev.as_raw_fd()).context("make a USB input non-blocking")?;
                self.wakeful.add(dev.as_raw_fd())?;
                skyward_sys::kmsg(&format!("{:?} plugged in as a {}", dev.name().unwrap_or("?"), if mouse { "mouse" } else { "keyboard" }))?;
                if mouse {
                    self.mice.push(Mouse { dev, path, at: (self.w / 2.0, self.h / 2.0), pressed: false });
                    self.shown_pointer = true;
                } else {
                    self.keyboards.push(Keyboard { dev, path, shift: false, ctrl: false, caps: false });
                }
            } else if keys {
                set_nonblocking(dev.as_raw_fd()).context("make buttons non-blocking")?;
                self.wakeful.add(dev.as_raw_fd())?;
                self.buttons.push((path, dev));
            }
        }
        Ok(())
    }

    /// Empty the watch's queue; true when /dev/input changed.
    fn changed(&self) -> Result<bool> {
        let mut buf = [0u8; 4096];
        let mut any = false;
        loop {
            let n = unsafe { libc::read(self.watch.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n >= 0 {
                any = true;
                continue;
            }
            let err = io::Error::last_os_error();
            match err.kind() {
                ErrorKind::WouldBlock => return Ok(any),
                ErrorKind::Interrupted => continue,
                _ => return Err(err).context("read /dev/input changes"),
            }
        }
    }

    /// Whether a touch panel has come up.
    pub fn has_panel(&self) -> bool {
        self.panel.is_some()
    }

    /// Readable while a device has something queued, or /dev/input changed.
    pub fn fd(&self) -> RawFd {
        self.wakeful.fd()
    }

    /// Everything the devices have queued, as touches and key presses.
    pub fn read(&mut self) -> Result<Vec<Event>> {
        if self.changed()? {
            self.scan()?;
        }
        let mut out = Vec::new();
        if let Some(panel) = &mut self.panel {
            match panel.read(self.w, self.h, &mut out) {
                Ok(()) => {}
                Err(e) if gone(&e) => {
                    eprintln!("input {}: removed", panel.path.display());
                    // The fingers it followed lift with it.
                    let at = monotonic_ms();
                    out.extend(panel.slots.lift_all().into_iter().map(|touch| Event::Touch(touch, at)));
                    self.seen.remove(&panel.path);
                    self.panel = None;
                }
                Err(e) => return Err(e).context("read touch events"),
            }
        }
        if std::mem::take(&mut self.shown_pointer)
            && let Some(m) = self.mice.last()
        {
            out.push(Event::Pointer(Some(m.at)));
        }
        let mut removed = Vec::new();
        for (i, m) in self.mice.iter_mut().enumerate() {
            match m.read(self.w, self.h, &mut out) {
                Ok(()) => {}
                Err(e) if gone(&e) => {
                    eprintln!("input {}: removed", m.path.display());
                    m.gone(&mut out);
                    removed.push(i);
                }
                Err(e) => return Err(e).context("read mouse events"),
            }
        }
        for i in removed.drain(..).rev() {
            let m = self.mice.remove(i);
            self.seen.remove(&m.path);
            if self.mice.is_empty() {
                out.push(Event::Pointer(None));
            }
        }
        for (i, k) in self.keyboards.iter_mut().enumerate() {
            match k.read(&mut out) {
                Ok(()) => {}
                Err(e) if gone(&e) => {
                    eprintln!("input {}: removed", k.path.display());
                    removed.push(i);
                }
                Err(e) => return Err(e).context("read keyboard events"),
            }
        }
        for i in removed.drain(..).rev() {
            let k = self.keyboards.remove(i);
            self.seen.remove(&k.path);
        }
        for (i, (path, b)) in self.buttons.iter_mut().enumerate() {
            match b.fetch_events() {
                Ok(events) => {
                    // The kernel's own repeats of a key held are left out;
                    // the UI times its own.
                    for e in events {
                        if let EventSummary::Key(_, code, value @ (0 | 1)) = e.destructure()
                            && let Some(k) = key_of(code)
                        {
                            out.push(Event::Key(k, value == 1));
                        }
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                Err(e) if gone(&e) => {
                    eprintln!("input {}: removed", path.display());
                    removed.push(i);
                }
                Err(e) => return Err(e).context("read button events"),
            }
        }
        for i in removed.into_iter().rev() {
            let (path, _) = self.buttons.remove(i);
            self.seen.remove(&path);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_keyboard_types_as_shift_and_caps_lock_stand() {
        assert_eq!(board_key(KeyCode::KEY_A, false, false, false), Some(Board::Char('a')));
        assert_eq!(board_key(KeyCode::KEY_A, true, false, false), Some(Board::Char('A')));
        assert_eq!(board_key(KeyCode::KEY_A, false, true, false), Some(Board::Char('A')));
        assert_eq!(board_key(KeyCode::KEY_A, true, true, false), Some(Board::Char('a')));
        assert_eq!(board_key(KeyCode::KEY_1, false, true, false), Some(Board::Char('1')), "Caps Lock leaves digits be");
        assert_eq!(board_key(KeyCode::KEY_1, true, false, false), Some(Board::Char('!')));
        assert_eq!(board_key(KeyCode::KEY_APOSTROPHE, true, false, false), Some(Board::Char('"')));
        assert_eq!(board_key(KeyCode::KEY_C, false, false, true), Some(Board::Ctrl('c')));
        assert_eq!(board_key(KeyCode::KEY_ENTER, false, false, false), Some(Board::Enter));
        assert_eq!(board_key(KeyCode::KEY_F1, false, false, false), None);
    }
}

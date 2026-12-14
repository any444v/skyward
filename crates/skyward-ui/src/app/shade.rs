//! The shade a finger pulls down from the status bar, as HyperOS has it:
//! from the bar's left half the notifications, under the time to the second
//! and the date; from its right half the control centre, with its tiles,
//! its sliders standing up and its round switches. A swipe across goes from
//! one to the other, a swipe up or a tap on nothing puts the shade away, and
//! a notification that may go is swiped off sideways.

use super::*;
use crate::icons::{self, Icon};
use crate::widgets;

/// How far a finger drags the shade down to open it all the way, in dp.
const PULL_DP: f32 = 320.0;
/// How fast the shade eases the rest of the way, as a spring's period.
const SHADE_PERIOD: f32 = 0.32;
/// How long a screenshot asked for from the shade waits for it to go.
const SHOT_AFTER_MS: u64 = 380;
/// How many messages the notifications keep, the oldest going first.
const REPORTS_KEPT: usize = 20;

/// Which side of the shade shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShadeSide {
    Notices,
    Controls,
}

/// A notification, by what it tells of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeId {
    /// adb listens on the WLAN: it stays while it does.
    WirelessAdb,
    /// A computer is offered internal storage: it stays while it is.
    FileTransfer,
    /// The battery is held short of full.
    ChargeHeld,
    /// A USB drive or an SD card is in.
    Drive(Place),
    /// Something went wrong, by its number among those told.
    Report(u32),
}

/// What a control of the shade does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ShadeAct {
    /// What the control does on a page, the shade staying.
    Do(Action),
    /// Open a page: the shade goes, and the page opens under it.
    Go(Action),
    /// Close the shade and open Settings at the row of this control.
    Setting(Action),
    /// Open the file manager at the top of a place.
    Files(Place),
    /// Turn wireless adb on or off, and adb with it where it is off.
    WirelessAdb,
    Torch,
    Screenshot,
    /// A slider standing up: a finger on it drags its level.
    Slider(Slider),
    /// Bring up a slider of its own over the control centre, as a switch
    /// held down does on HyperOS.
    Popup(Slider),
    /// Put that slider away.
    ClosePopup,
    /// Turn the charge limit off, or on again at the level it had.
    ChargeLimit,
    /// A notification's card, to be tapped or swiped away.
    Card(NoticeId),
    ClearAll,
}

/// A notification as the shade shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub id: NoticeId,
    pub icon: Icon,
    pub color: Rgba,
    pub title: String,
    pub text: String,
    /// When it came, on the clock, where that is worth telling.
    pub when: Option<String>,
    /// A button under it: its words and what it does.
    pub button: Option<(String, ShadeAct)>,
    /// What tapping it does.
    pub tap: Option<ShadeAct>,
    /// It stays until what it tells of ends: no swipe takes it away.
    pub sticky: bool,
}

/// A message the runtime reported, kept as a notification.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Report {
    id: u32,
    text: String,
    at: i64,
}

/// A big tile, a round switch or a slider of the control centre.
#[derive(Clone, Debug, PartialEq)]
struct Control {
    mark: Mark,
    label: String,
    sub: Option<String>,
    on: bool,
    act: ShadeAct,
    /// Where a big tile's right part opens its page.
    more: Option<ShadeAct>,
    /// What holding it down does.
    hold: Option<ShadeAct>,
}

/// A slider brought up over the control centre on its own.
#[derive(Clone, Debug, PartialEq)]
struct Popup {
    which: Slider,
    mark: Mark,
    title: String,
    value: String,
    level: f32,
    /// The switch under it: whether it is on, and what tapping it does.
    switch: Option<(bool, ShadeAct)>,
}

/// Everything the shade shows: drawn anew only where this changes.
#[derive(Clone, Debug, PartialEq)]
struct Model {
    side: ShadeSide,
    dark: bool,
    lang: Lang,
    clock: String,
    date: String,
    notices: Vec<Notice>,
    tiles: Vec<Control>,
    sliders: [Upright; 2],
    switches: Vec<Control>,
    /// The card being swiped, and how far.
    swiped: Option<(NoticeId, i32)>,
    /// The control under a finger, drawn pressed.
    pressed: Option<ShadeAct>,
    popup: Option<Popup>,
}

/// What the shade's finger does.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grip {
    /// Dragging the shade down or up: where the finger was when the shade
    /// stood at `level0`.
    Pull { y0: f32, level0: f32 },
    /// Down on the open shade since `at`, not yet moved far enough to
    /// tell.
    Press { x0: f32, y0: f32, act: Option<ShadeAct>, at: u64 },
    /// Held down long enough that what holding does was done: the finger
    /// does nothing more until it is lifted.
    Held,
    /// Moved across: a card taken sideways, or the shade turned over to
    /// its other side.
    Swipe { x0: f32, card: Option<NoticeId> },
    /// A slider dragged from where it stood at `level0`.
    Slide { which: Slider, y0: f32, level0: f32, span: f32 },
}

/// A slider standing up: what it sets, its mark, and where it stands.
type Upright = (Slider, Mark, f32);

/// What the shade was drawn from, the drawing, and where its controls are.
type Art = (Model, Canvas, Vec<(Rect, ShadeAct)>);

pub(super) struct Shade {
    side: ShadeSide,
    /// Where the shade stands while a finger holds it, 0 to 1.
    held: Option<f32>,
    /// Where it eases from, to, and since when, once let go.
    from: f32,
    to: f32,
    since: u64,
    finger: Option<(u32, Grip)>,
    /// The finger's last two places down the screen, and when, for how
    /// fast it went.
    track: [(u64, f32); 2],
    /// The page as it was when the shade came, blurred, and whether it
    /// was tinted dark.
    frost: Option<(Canvas, bool)>,
    art: Option<Art>,
    swiped: Option<(NoticeId, i32)>,
    /// How far across a swipe that took no card has gone.
    turn: f32,
    /// The slider brought up on its own, where one is.
    popup: Option<Slider>,
}

impl Shade {
    fn level(&self, now: u64) -> f32 {
        if let Some(held) = self.held {
            return held;
        }
        self.from + (self.to - self.from) * motion::settle(now.saturating_sub(self.since), SHADE_PERIOD)
    }

    fn moving(&self, now: u64) -> bool {
        self.held.is_none() && self.level(now) != self.to
    }

    fn ease(&mut self, to: f32, now: u64) {
        self.from = self.level(now);
        self.held = None;
        self.to = to;
        self.since = now;
    }
}

/// The marks the shade draws that the pages' icons have no glyph for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mark {
    Glyph(Icon),
    Torch,
    Bolt,
    Moon,
    Sun,
    Vibrate,
    Shot,
    Close,
}

impl App {
    /// How far down the shade stands at `now`, 0 where it is away.
    pub(super) fn shade_level(&self, now: u64) -> f32 {
        self.shade.as_ref().map_or(0.0, |s| s.level(now))
    }

    pub fn shade_shown(&self) -> bool {
        self.shade.is_some()
    }

    /// Whether the page under the shade has been blurred for it.
    pub(super) fn shade_frosted(&self) -> bool {
        self.shade.as_ref().is_some_and(|s| s.frost.as_ref().is_some_and(|(_, dark)| *dark == self.state.dark))
    }

    /// Whether the shade moves on its own, or shows a clock that ticks.
    pub(super) fn shade_deadline(&self, now: u64) -> Option<u64> {
        let s = self.shade.as_ref()?;
        if let Some((_, Grip::Press { act: Some(act), at, .. })) = s.finger
            && self.hold_of(act).is_some()
        {
            return Some(now.max(at + LONG_PRESS_MS).min(now + 250));
        }
        Some(if s.moving(now) { now } else { now + 250 })
    }

    /// Time passing: the shade easing, gone once it is all the way up, and
    /// a screenshot asked for from it once it has gone.
    pub(super) fn tick_shade(&mut self, now: u64) -> Vec<Effect> {
        let mut fx = Vec::new();
        // A control held down long enough does what holding it does.
        if let Some(s) = &mut self.shade
            && let Some((finger, Grip::Press { act: Some(act), at, .. })) = s.finger
            && now >= at + LONG_PRESS_MS
        {
            let held = self.hold_of(act);
            if let Some(hold) = held {
                let s = self.shade.as_mut().expect("the shade is down");
                s.finger = Some((finger, Grip::Held));
                fx.extend(self.shade_act(hold, now));
            }
        }
        if let Some(s) = &self.shade {
            if s.moving(now) {
                self.dirty = true;
            } else if s.to <= 0.0 && s.finger.is_none() {
                self.shade = None;
                self.dirty = true;
            }
        }
        if self.shot_due.is_some_and(|at| now >= at) && self.shade.is_none() {
            self.shot_due = None;
            let to = self.state.screenshots_to;
            let drive = (to != Place::Storage && self.state.place_open(to)).then_some(to);
            fx.push(Effect::Screenshot { storage: self.state.place_open(Place::Storage), drive });
        }
        // A drive taken out shows its notification again once it is back.
        self.dismissed.retain(|id| match id {
            NoticeId::Drive(place) => self.state.drive(*place).is_some(),
            _ => true,
        });
        fx
    }

    /// The second the clock shows has turned: the shade's clock shows it.
    pub(super) fn shade_second(&mut self, unix: i64) {
        if self.unix != unix {
            self.unix = unix;
            if self.shade.is_some() {
                self.dirty = true;
            }
        }
    }

    /// Keep what the runtime reported among the notifications.
    pub(super) fn keep_report(&mut self, text: &str) {
        self.report_seq += 1;
        self.reports.push(Report { id: self.report_seq, text: text.to_string(), at: self.unix });
        if self.reports.len() > REPORTS_KEPT {
            self.reports.remove(0);
        }
    }

    /// Put the shade away, easing up.
    pub(super) fn close_shade(&mut self, now: u64) {
        if let Some(s) = &mut self.shade {
            s.ease(0.0, now);
            s.finger = None;
            self.dirty = true;
        }
    }

    /// Back, with the shade down, puts it away.
    pub(super) fn shade_back(&mut self, now: u64) -> bool {
        if let Some(s) = &mut self.shade
            && s.popup.take().is_some()
        {
            self.dirty = true;
            return true;
        }
        if self.shade.as_ref().is_some_and(|s| s.to > 0.0) {
            self.close_shade(now);
            return true;
        }
        false
    }

    /// A finger on the glass, where the shade takes it: one coming down on
    /// the status bar pulls the shade down, and while the shade is down it
    /// takes every finger. Gives what the touch asks of the runtime, or
    /// none where the page is to have it.
    pub(super) fn shade_touch(&mut self, ev: Touch, now: u64) -> Option<Vec<Effect>> {
        let t = self.full_theme();
        let m = t.m;
        let bar = m.status_cy * 2.0;
        if self.shade.is_none() {
            let Touch::Down(finger, x, y) = ev else { return None };
            if y > bar || self.finger.is_some() || !self.key_holds.is_empty() {
                return None;
            }
            let side = if x < m.w as f32 / 2.0 { ShadeSide::Notices } else { ShadeSide::Controls };
            self.shade = Some(Shade {
                side,
                held: Some(0.0),
                from: 0.0,
                to: 0.0,
                since: now,
                finger: Some((finger, Grip::Pull { y0: y, level0: 0.0 })),
                track: [(now, y); 2],
                frost: None,
                art: None,
                swiped: None,
                turn: 0.0,
                popup: None,
            });
            self.drag = Drag::Idle;
            self.close_menu();
            self.dirty = true;
            return Some(Vec::new());
        }
        let span = m.dp(PULL_DP);
        let slop = m.dp(8.0);
        let mut fx = Vec::new();
        let s = self.shade.as_mut().expect("the shade is down");
        match ev {
            Touch::Down(finger, x, y) => {
                if s.finger.is_some() {
                    return Some(fx);
                }
                s.track = [(now, y); 2];
                // A finger on the shade as it moves holds it where it is.
                if s.held.is_none() && s.moving(now) {
                    let level = s.level(now);
                    s.held = Some(level);
                    s.finger = Some((finger, Grip::Pull { y0: y, level0: level }));
                    return Some(fx);
                }
                let act = s.art.as_ref().and_then(|(_, _, hits)| hits.iter().rev().find(|(r, _)| r.contains(x, y)).map(|(_, a)| *a));
                let grip = match act {
                    Some(ShadeAct::Slider(which)) => {
                        let rect = s.art.as_ref().and_then(|(_, _, hits)| hits.iter().find(|(_, a)| *a == ShadeAct::Slider(which)).map(|(r, _)| *r));
                        let level0 = self.level(which);
                        Grip::Slide { which, y0: y, level0, span: rect.map_or(span, |r| r.h) }
                    }
                    _ => Grip::Press { x0: x, y0: y, act, at: now },
                };
                let s = self.shade.as_mut().expect("the shade is down");
                s.finger = Some((finger, grip));
                self.dirty = true;
            }
            Touch::Move(finger, x, y) => {
                let Some((held, grip)) = s.finger else { return Some(fx) };
                if held != finger {
                    return Some(fx);
                }
                s.track = [s.track[1], (now, y)];
                match grip {
                    Grip::Pull { y0, level0 } => {
                        s.held = Some((level0 + (y - y0) / span).clamp(0.0, 1.0));
                        self.dirty = true;
                    }
                    Grip::Held => {}
                    Grip::Press { x0, y0, act, at } => {
                        let (dx, dy) = (x - x0, y - y0);
                        if dy.abs() > slop && dy.abs() > dx.abs() {
                            if dy < 0.0 {
                                s.held = Some(1.0);
                                s.finger = Some((finger, Grip::Pull { y0, level0: 1.0 }));
                            } else {
                                s.finger = Some((finger, Grip::Press { x0, y0, act: None, at }));
                            }
                            self.dirty = true;
                        } else if dx.abs() > slop {
                            let card = match act {
                                Some(ShadeAct::Card(id)) if self.dismissible(id) => Some(id),
                                _ => None,
                            };
                            let s = self.shade.as_mut().expect("the shade is down");
                            s.finger = Some((finger, Grip::Swipe { x0, card }));
                            s.swiped = card.map(|id| (id, dx as i32));
                            self.dirty = true;
                        }
                    }
                    Grip::Swipe { x0, card: Some(id) } => {
                        s.swiped = Some((id, (x - x0) as i32));
                        self.dirty = true;
                    }
                    Grip::Swipe { x0, card: None } => s.turn = x - x0,
                    Grip::Slide { which, y0, level0, span } => {
                        self.put_level(which, level0 + (y0 - y) / span);
                        // The flashlight's slider lights it, as on HyperOS.
                        if which == Slider::Torch && self.state.torch == Some(false) {
                            self.state.torch = Some(true);
                        }
                        self.layer = None;
                        self.dirty = true;
                    }
                }
            }
            Touch::Up(finger) => {
                let Some((held, grip)) = s.finger else { return Some(fx) };
                if held != finger {
                    return Some(fx);
                }
                s.finger = None;
                let w = m.w as f32;
                match grip {
                    Grip::Pull { .. } => {
                        let [(t0, y0), (t1, y1)] = s.track;
                        let speed = if t1 > t0 { (y1 - y0) / (t1 - t0) as f32 } else { 0.0 };
                        let level = s.level(now);
                        let open = if speed > 0.4 {
                            true
                        } else if speed < -0.4 {
                            false
                        } else {
                            level > 0.4
                        };
                        s.ease(if open { 1.0 } else { 0.0 }, now);
                    }
                    Grip::Held => {}
                    Grip::Press { act: Some(act), .. } => fx.extend(self.shade_act(act, now)),
                    // A tap on nothing puts the shade away.
                    Grip::Press { act: None, .. } if s.popup.is_some() => s.popup = None,
                    Grip::Press { act: None, .. } => self.close_shade(now),
                    Grip::Swipe { card, .. } => {
                        let dx = s.swiped.map_or(0, |(_, dx)| dx) as f32;
                        let turn = std::mem::take(&mut s.turn);
                        s.swiped = None;
                        match card {
                            Some(id) if dx.abs() > w * 0.3 => self.dismiss(id),
                            Some(_) => {}
                            None => self.shade_turn(turn),
                        }
                    }
                    Grip::Slide { which, .. } => {
                        self.refresh();
                        if which == Slider::Vibration && self.state.vibrate {
                            fx.push(Effect::Haptic);
                        }
                    }
                }
                self.dirty = true;
            }
        }
        Some(fx)
    }

    /// A finger lifted from a swipe across the shade that took no card:
    /// far enough, the shade turns over to its other side.
    pub(super) fn shade_turn(&mut self, dx: f32) {
        if self.shade.as_ref().is_some_and(|s| s.popup.is_some()) {
            return;
        }
        let w = self.w as f32;
        if let Some(s) = &mut self.shade {
            let to = match (s.side, dx) {
                (ShadeSide::Notices, dx) if dx < -w * 0.2 => ShadeSide::Controls,
                (ShadeSide::Controls, dx) if dx > w * 0.2 => ShadeSide::Notices,
                (side, _) => side,
            };
            if to != s.side {
                s.side = to;
                self.dirty = true;
            }
        }
    }

    fn dismissible(&self, id: NoticeId) -> bool {
        !matches!(id, NoticeId::WirelessAdb | NoticeId::FileTransfer | NoticeId::ChargeHeld)
    }

    fn dismiss(&mut self, id: NoticeId) {
        match id {
            NoticeId::Report(n) => self.reports.retain(|r| r.id != n),
            other if self.dismissible(other) && !self.dismissed.contains(&other) => self.dismissed.push(other),
            _ => {}
        }
        self.dirty = true;
    }

    /// Carry out what a control of the shade does.
    fn shade_act(&mut self, act: ShadeAct, now: u64) -> Vec<Effect> {
        let mut fx = Vec::new();
        match act {
            ShadeAct::Do(action) => {
                fx.extend(self.act(action, now));
                // The page under the shade may show what changed.
                if let Some(s) = &mut self.shade {
                    s.frost = None;
                }
            }
            ShadeAct::Go(action) => {
                self.close_shade(now);
                fx.extend(self.act(action, now));
            }
            ShadeAct::Setting(row) => {
                self.close_shade(now);
                fx.extend(self.act(Action::Open(Screen::Settings), now));
                // The QR code under wireless debugging shows whole once the
                // row after it, charging's, is in view.
                let qr = row == Action::Toggle(Switch::WirelessAdb) && self.state.wlan_address().is_some() && self.state.can_stop_charging;
                let row = if qr { Action::Open(Screen::ChargeStop) } else { row };
                self.bring = Some((row, None));
            }
            ShadeAct::Popup(which) => {
                if let Some(s) = &mut self.shade {
                    s.popup = Some(which);
                }
            }
            ShadeAct::ClosePopup => {
                if let Some(s) = &mut self.shade {
                    s.popup = None;
                }
            }
            ShadeAct::ChargeLimit => {
                match self.state.charge_stop.take() {
                    Some(at) => self.charge_stop_kept = at,
                    None => self.state.charge_stop = Some(self.charge_stop_kept),
                }
                if self.screen() == Screen::ChargeStop || self.screen() == Screen::Settings {
                    self.refresh();
                }
            }
            ShadeAct::Files(place) => {
                self.close_shade(now);
                if self.screen() != Screen::Files {
                    fx.extend(self.act(Action::Open(Screen::Files), now));
                }
                fx.extend(self.act(Action::GoTo(place), now));
            }
            ShadeAct::WirelessAdb => {
                if !self.state.wireless_adb && !self.state.adb {
                    fx.extend(self.act(Action::Toggle(Switch::Adb), now));
                }
                fx.extend(self.act(Action::Toggle(Switch::WirelessAdb), now));
            }
            ShadeAct::Torch => {
                if let Some(on) = &mut self.state.torch {
                    *on = !*on;
                    fx.push(Effect::Torch(*on));
                }
            }
            ShadeAct::Screenshot => {
                self.close_shade(now);
                self.shot_due = Some(now + SHOT_AFTER_MS);
            }
            ShadeAct::Slider(_) => {}
            ShadeAct::Card(id) => {
                let tap = self.notices().into_iter().find(|n| n.id == id).and_then(|n| n.tap);
                if let Some(tap) = tap {
                    fx.extend(self.shade_act(tap, now));
                }
            }
            ShadeAct::ClearAll => {
                self.reports.clear();
                for n in self.notices() {
                    if !n.sticky {
                        self.dismiss(n.id);
                    }
                }
                self.close_shade(now);
            }
        }
        if self.state.vibrate && !matches!(act, ShadeAct::Slider(_) | ShadeAct::Card(_)) {
            fx.push(Effect::Haptic);
        }
        self.dirty = true;
        fx
    }

    /// The notifications, those that stay first, then the newest.
    pub fn notices(&self) -> Vec<Notice> {
        let (s, l) = (&self.state, self.state.lang);
        let mut out = Vec::new();
        if s.adb && s.wireless_adb {
            let text = match s.wlan_address() {
                Some(address) => format!("adb connect {address}:{WIRELESS_ADB_PORT}"),
                None => l.pick(texts::settings::WIRELESS_ADB_NO_WLAN).to_string(),
            };
            out.push(Notice {
                id: NoticeId::WirelessAdb,
                icon: Icon::Terminal,
                color: Rgba::rgb(0x30, 0xb1, 0x5b),
                title: l.pick(texts::shade::WIRELESS_ADB_ON).to_string(),
                text,
                when: None,
                button: Some((l.pick(texts::shade::TURN_OFF).to_string(), ShadeAct::Do(Action::Toggle(Switch::WirelessAdb)))),
                tap: Some(ShadeAct::Setting(Action::Toggle(Switch::WirelessAdb))),
                sticky: true,
            });
        }
        if s.file_transfer {
            out.push(Notice {
                id: NoticeId::FileTransfer,
                icon: Icon::Usb,
                color: Rgba::rgb(0x2f, 0x7c, 0xf6),
                title: l.pick(texts::shade::FILE_TRANSFER_ON).to_string(),
                text: l.pick(texts::shade::FILE_TRANSFER_SUB).to_string(),
                when: None,
                button: Some((l.pick(texts::shade::TURN_OFF).to_string(), ShadeAct::Do(Action::Toggle(Switch::FileTransfer)))),
                tap: Some(ShadeAct::Setting(Action::Toggle(Switch::FileTransfer))),
                sticky: true,
            });
        }
        if let (true, Some(stop)) = (s.charge_held, s.charge_stop) {
            out.push(Notice {
                id: NoticeId::ChargeHeld,
                icon: Icon::Battery,
                color: Rgba::rgb(0x30, 0xb1, 0x5b),
                title: texts::shade::charge_held(l, stop),
                text: texts::shade::charge_held_sub(l, stop.saturating_sub(CHARGE_RESUME)),
                when: None,
                button: None,
                tap: Some(ShadeAct::Go(Action::Open(Screen::ChargeStop))),
                sticky: true,
            });
        }
        for place in [Place::UsbDrive, Place::SdCard] {
            if self.dismissed.contains(&NoticeId::Drive(place)) {
                continue;
            }
            let (title, text, tap) = match (s.drive(place), place) {
                (Some(UsbDrive::Shown), Place::SdCard) => (texts::shade::SD_CARD_IN, l.pick(texts::shade::BROWSE).to_string(), Some(ShadeAct::Files(place))),
                (Some(UsbDrive::Shown), _) => (texts::shade::USB_DRIVE_IN, l.pick(texts::shade::BROWSE).to_string(), Some(ShadeAct::Files(place))),
                (Some(UsbDrive::Unreadable(why)), Place::SdCard) => (texts::sd_card::UNREADABLE, why.clone(), Some(ShadeAct::Go(Action::Open(Screen::Mount)))),
                (Some(UsbDrive::Unreadable(why)), _) => (texts::usb_drive::UNREADABLE, why.clone(), Some(ShadeAct::Go(Action::Open(Screen::Mount)))),
                _ => continue,
            };
            out.push(Notice {
                id: NoticeId::Drive(place),
                icon: Icon::UsbDrive,
                color: Rgba::rgb(0xff, 0x8a, 0x00),
                title: l.pick(title).to_string(),
                text,
                when: None,
                button: None,
                tap,
                sticky: false,
            });
        }
        for r in self.reports.iter().rev() {
            out.push(Notice {
                id: NoticeId::Report(r.id),
                icon: Icon::Log,
                color: Rgba::rgb(0xf0, 0x4a, 0x3c),
                title: "Skyward".to_string(),
                text: r.text.clone(),
                when: Some(fmt::clock(r.at, self.state.zone())),
                button: None,
                tap: None,
                sticky: false,
            });
        }
        out
    }

    /// What the control centre's tiles, sliders and switches show.
    fn controls(&self) -> (Vec<Control>, [Upright; 2], Vec<Control>) {
        let (s, l) = (&self.state, self.state.lang);
        let mut tiles = Vec::new();
        if let Some(w) = &s.wlan {
            let on = matches!(w.power, Power::On | Power::Starting);
            let sub = match (&w.power, &w.joined) {
                (Power::On, Some(j)) => j.name.clone(),
                (Power::On | Power::Starting, _) => l.pick(texts::shade::ON).to_string(),
                _ => l.pick(texts::shade::OFF).to_string(),
            };
            tiles.push(Control {
                mark: Mark::Glyph(Icon::Wlan),
                label: l.pick(texts::page::WLAN).to_string(),
                sub: Some(sub),
                on,
                act: ShadeAct::Do(Action::Toggle(Switch::Wlan)),
                more: Some(ShadeAct::Go(Action::Open(Screen::Wlan))),
                hold: Some(ShadeAct::Go(Action::Open(Screen::Wlan))),
            });
        }
        let wireless = s.adb && s.wireless_adb;
        let sub = match (wireless, s.wlan_address()) {
            (true, Some(address)) => format!("{address}:{WIRELESS_ADB_PORT}"),
            (true, None) => l.pick(texts::shade::ON).to_string(),
            (false, _) => l.pick(texts::shade::OFF).to_string(),
        };
        tiles.push(Control {
            mark: Mark::Glyph(Icon::Terminal),
            label: l.pick(texts::settings::WIRELESS_ADB).to_string(),
            sub: Some(sub),
            on: wireless,
            act: ShadeAct::WirelessAdb,
            more: Some(ShadeAct::Setting(Action::Toggle(Switch::WirelessAdb))),
            hold: Some(ShadeAct::Setting(Action::Toggle(Switch::WirelessAdb))),
        });
        // While the flashlight is lit, the first slider sets how brightly,
        // as HyperOS's does.
        let first = if s.torch == Some(true) {
            (Slider::Torch, Mark::Torch, s.torch_level)
        } else {
            (Slider::Brightness, Mark::Sun, slider_place(s.brightness))
        };
        let sliders = [first, (Slider::Vibration, Mark::Vibrate, s.vibration)];
        let mut switches = Vec::new();
        // Held down, a switch with a level of its own brings its slider up,
        // and one with a setting opens Settings at it.
        let mut switch = |mark: Mark, label: &str, on: bool, act: ShadeAct, hold: Option<ShadeAct>| {
            switches.push(Control { mark, label: label.to_string(), sub: None, on, act, more: None, hold });
        };
        if let Some(on) = s.torch {
            switch(Mark::Torch, l.pick(texts::shade::TORCH), on, ShadeAct::Torch, Some(ShadeAct::Popup(Slider::Torch)));
        }
        if s.charge_limit {
            let row = ShadeAct::Setting(Action::Toggle(Switch::FastCharging));
            switch(Mark::Bolt, l.pick(texts::settings::FAST_CHARGING), s.fast_charging, ShadeAct::Do(Action::Toggle(Switch::FastCharging)), Some(row));
        }
        let themes = ShadeAct::Go(Action::Open(Screen::Settings));
        switch(Mark::Moon, l.pick(texts::shade::DARK_MODE), s.dark, ShadeAct::Do(Action::Theme { dark: !s.dark }), Some(themes));
        let strength = Some(ShadeAct::Popup(Slider::Vibration));
        switch(Mark::Vibrate, l.pick(texts::shade::VIBRATION), s.vibrate, ShadeAct::Do(Action::Toggle(Switch::Vibrate)), strength);
        let row = Some(ShadeAct::Setting(Action::Toggle(Switch::FileTransfer)));
        switch(Mark::Glyph(Icon::Usb), l.pick(texts::settings::FILE_TRANSFER), s.file_transfer, ShadeAct::Do(Action::Toggle(Switch::FileTransfer)), row);
        let row = Some(ShadeAct::Setting(Action::Toggle(Switch::Adb)));
        switch(Mark::Glyph(Icon::Terminal), l.pick(texts::shade::USB_DEBUGGING), s.adb, ShadeAct::Do(Action::Toggle(Switch::Adb)), row);
        let row = Some(ShadeAct::Setting(Action::ScreenshotsTo(s.screenshots_to)));
        switch(Mark::Shot, l.pick(texts::shade::SCREENSHOT), false, ShadeAct::Screenshot, row);
        switch(Mark::Glyph(Icon::Power), l.pick(texts::page::REBOOT), false, ShadeAct::Go(Action::Open(Screen::Reboot)), None);
        switch(Mark::Glyph(Icon::Folder), l.pick(texts::shade::FILES), false, ShadeAct::Go(Action::Open(Screen::Files)), None);
        switch(Mark::Glyph(Icon::Terminal), l.pick(texts::page::TERMINAL), false, ShadeAct::Go(Action::Open(Screen::Terminal)), None);
        switch(Mark::Glyph(Icon::Phone), l.pick(texts::shade::HW_TEST), false, ShadeAct::Go(Action::Open(Screen::HwTest)), None);
        if s.can_stop_charging {
            let limit = Some(ShadeAct::Popup(Slider::ChargeStop));
            switch(Mark::Glyph(Icon::Battery), l.pick(texts::shade::CHARGE_STOP), s.charge_stop.is_some(), ShadeAct::ChargeLimit, limit);
        }
        (tiles, sliders, switches)
    }

    fn shade_model(&self) -> Model {
        let s = self.shade.as_ref().expect("the shade is down");
        let (l, zone) = (self.state.lang, self.state.zone());
        let (tiles, sliders, switches) = self.controls();
        let pressed = match s.finger {
            Some((_, Grip::Press { act: Some(act), .. })) if !matches!(act, ShadeAct::Card(_)) => Some(act),
            _ => None,
        };
        Model {
            side: s.side,
            dark: self.state.dark,
            lang: l,
            clock: fmt::clock_seconds(self.unix, zone),
            date: fmt::weekday_date(l, self.unix, zone),
            notices: self.notices(),
            tiles,
            sliders,
            switches,
            swiped: s.swiped,
            pressed,
            popup: s.popup.map(|which| self.popup(which)),
        }
    }

    /// What holding down the control that does `act` does, where it does
    /// anything.
    fn hold_of(&self, act: ShadeAct) -> Option<ShadeAct> {
        if self.shade.as_ref().is_some_and(|s| s.popup.is_some() || s.side != ShadeSide::Controls) {
            return None;
        }
        let (tiles, _, switches) = self.controls();
        tiles.iter().chain(switches.iter()).find(|c| c.act == act || c.more == Some(act)).and_then(|c| c.hold)
    }

    /// The slider brought up on its own for `which`.
    fn popup(&self, which: Slider) -> Popup {
        let (s, l) = (&self.state, self.state.lang);
        let percent = |level: f32| format!("{}%", (level * 100.0).round() as u32);
        let (mark, title, value, switch) = match which {
            Slider::Torch => (Mark::Torch, l.pick(texts::hw_test::TORCH_LEVEL), percent(s.torch_level), s.torch.map(|on| (on, ShadeAct::Torch))),
            Slider::ChargeStop => (Mark::Glyph(Icon::Battery), l.pick(texts::charge_stop::TITLE), fmt::charge_stop(l, s.charge_stop), None),
            Slider::Vibration => (Mark::Vibrate, l.pick(texts::settings::VIBRATION_INTENSITY), percent(s.vibration), Some((s.vibrate, ShadeAct::Do(Action::Toggle(Switch::Vibrate))))),
            Slider::Brightness => (Mark::Sun, l.pick(texts::settings::SCREEN_BRIGHTNESS), percent(slider_place(s.brightness)), None),
        };
        Popup { which, mark, title: title.to_string(), value, level: self.level(which), switch }
    }

    /// The shade `level` of the way down over the page drawn on `out`, and
    /// the status bar over it.
    pub(super) fn compose_shade(&mut self, out: &mut Canvas, f: &Fonts, info: &DeviceInfo, clock: &str, level: f32) {
        let t = self.full_theme();
        let model = self.shade_model();
        let dark = self.state.dark;
        let s = self.shade.as_mut().expect("the shade is down");
        if s.frost.as_ref().is_none_or(|(_, was)| *was != dark) {
            s.frost = Some((frost(out, t.m.px_per_dp, dark), dark));
        }
        if s.art.as_ref().is_none_or(|(shown, ..)| *shown != model) {
            let (canvas, hits) = draw_shade(&model, &t, f);
            s.art = Some((model, canvas, hits));
        }
        let (frost, _) = s.frost.as_ref().expect("made above");
        if level >= 1.0 {
            out.data.copy_from_slice(&frost.data);
        } else {
            out.lay(frost, 0, 0, level);
        }
        let (_, art, _) = s.art.as_ref().expect("drawn above");
        let dy = -((1.0 - level) * t.m.dp(56.0)).round() as i32;
        out.lay(art, 0, dy, level);
        let ink = if dark { Rgba::rgb(255, 255, 255) } else { Rgba::rgb(0, 0, 0) };
        if level > 0.5 {
            widgets::status_bar(out, &t, f, &self.bar(clock, info), ink);
        }
    }
}

/// The page under the shade, blurred and tinted: shrunk an eighth across,
/// smoothed, then stretched back.
fn frost(src: &Canvas, px_per_dp: f32, dark: bool) -> Canvas {
    let k = ((px_per_dp * 4.0).round() as usize).max(2);
    let (w, h) = (src.w as usize, src.h as usize);
    let (sw, sh) = (w.div_ceil(k), h.div_ceil(k));
    let mut small = vec![[0f32; 3]; sw * sh];
    for sy in 0..sh {
        for sx in 0..sw {
            let (mut sum, mut n) = ([0f32; 3], 0f32);
            let mut y = sy * k;
            while y < ((sy + 1) * k).min(h) {
                let mut x = sx * k;
                while x < ((sx + 1) * k).min(w) {
                    let p = (y * w + x) * 4;
                    for c in 0..3 {
                        sum[c] += src.data[p + c] as f32;
                    }
                    n += 1.0;
                    x += 2;
                }
                y += 2;
            }
            small[sy * sw + sx] = sum.map(|v| v / n.max(1.0));
        }
    }
    // Three box passes each way come close to a Gaussian.
    let r = 2isize;
    for _ in 0..3 {
        let mut next = small.clone();
        for y in 0..sh {
            for x in 0..sw {
                let mut sum = [0f32; 3];
                for d in -r..=r {
                    let xx = (x as isize + d).clamp(0, sw as isize - 1) as usize;
                    for c in 0..3 {
                        sum[c] += small[y * sw + xx][c];
                    }
                }
                next[y * sw + x] = sum.map(|v| v / (2 * r + 1) as f32);
            }
        }
        for y in 0..sh {
            for x in 0..sw {
                let mut sum = [0f32; 3];
                for d in -r..=r {
                    let yy = (y as isize + d).clamp(0, sh as isize - 1) as usize;
                    for c in 0..3 {
                        sum[c] += next[yy * sw + x][c];
                    }
                }
                small[y * sw + x] = sum.map(|v| v / (2 * r + 1) as f32);
            }
        }
    }
    let (tint, keep) = if dark { ([0f32, 0.0, 0.0], 0.42) } else { ([246f32, 246.0, 248.0], 0.38) };
    let mut out = Canvas::filled(src.w, src.h, Rgba::rgb(0, 0, 0));
    for y in 0..h {
        let fy = ((y as f32 + 0.5) / k as f32 - 0.5).clamp(0.0, (sh - 1) as f32);
        let (y0, ty) = (fy.floor() as usize, fy.fract());
        let y1 = (y0 + 1).min(sh - 1);
        for x in 0..w {
            let fx = ((x as f32 + 0.5) / k as f32 - 0.5).clamp(0.0, (sw - 1) as f32);
            let (x0, tx) = (fx.floor() as usize, fx.fract());
            let x1 = (x0 + 1).min(sw - 1);
            let p = (y * w + x) * 4;
            for c in 0..3 {
                let top = small[y0 * sw + x0][c] * (1.0 - tx) + small[y0 * sw + x1][c] * tx;
                let bottom = small[y1 * sw + x0][c] * (1.0 - tx) + small[y1 * sw + x1][c] * tx;
                let v = top * (1.0 - ty) + bottom * ty;
                out.data[p + c] = (v * keep + tint[c] * (1.0 - keep)).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// The shade's colours, over its frost.
struct Ink {
    text: Rgba,
    sub: Rgba,
    card: Rgba,
    off: Rgba,
    on: Rgba,
    on_text: Rgba,
    pressed: Rgba,
    /// A slider's track, under its light.
    track: Rgba,
}

fn ink(dark: bool) -> Ink {
    if dark {
        Ink {
            text: Rgba::rgb(255, 255, 255),
            sub: Rgba::rgb(255, 255, 255).with_alpha(150),
            card: Rgba::rgb(44, 44, 46).with_alpha(225),
            off: Rgba::rgb(255, 255, 255).with_alpha(40),
            on: Rgba::rgb(0x34, 0x82, 0xff),
            on_text: Rgba::rgb(255, 255, 255),
            pressed: Rgba::rgb(255, 255, 255).with_alpha(70),
            track: Rgba::rgb(255, 255, 255).with_alpha(40),
        }
    } else {
        Ink {
            text: Rgba::rgb(0, 0, 0),
            sub: Rgba::rgb(0, 0, 0).with_alpha(140),
            card: Rgba::rgb(255, 255, 255).with_alpha(225),
            off: Rgba::rgb(255, 255, 255).with_alpha(190),
            on: Rgba::rgb(0x34, 0x82, 0xff),
            on_text: Rgba::rgb(255, 255, 255),
            pressed: Rgba::rgb(0, 0, 0).with_alpha(30),
            track: Rgba::rgb(0, 0, 0).with_alpha(26),
        }
    }
}

/// Draw the shade's side `model` tells of, clear where it shows nothing,
/// and where each of its controls is.
fn draw_shade(model: &Model, t: &Theme, f: &Fonts) -> (Canvas, Vec<(Rect, ShadeAct)>) {
    let m = &t.m;
    let mut c = Canvas::new(m.w, m.h);
    let mut hits = Vec::new();
    let k = ink(model.dark);
    let d = |v: f32| m.dp(v);
    let w = m.w as f32;
    let x0 = d(18.0);
    // The time to the second and the date, the settings' gear at the right.
    let (clock_px, date_px) = match model.side {
        ShadeSide::Notices => (d(50.0), d(15.0)),
        ShadeSide::Controls => (d(36.0), d(14.0)),
    };
    let top = m.status_cy * 2.0 + d(18.0);
    c.text(&f.title, &model.clock, x0, top + clock_px * 0.78, clock_px, k.text, None);
    let date_y = top + clock_px + d(8.0);
    c.text(&f.body, &model.date, x0 + d(2.0), date_y + date_px * 0.8, date_px, k.sub, None);
    let gear = Rect { x: w - x0 - d(40.0), y: top + clock_px / 2.0 - d(20.0), w: d(40.0), h: d(40.0) };
    c.fill_circle(gear.x + gear.w / 2.0, gear.y + gear.h / 2.0, d(20.0), k.off);
    icons::glyph(&mut c, Icon::Gear, gear.x + gear.w / 2.0, gear.y + gear.h / 2.0, d(30.0), k.text);
    hits.push((gear, ShadeAct::Go(Action::Open(Screen::Settings))));
    let y = date_y + date_px + d(22.0);
    match model.side {
        ShadeSide::Notices => draw_notices(&mut c, t, f, model, &k, y, &mut hits),
        ShadeSide::Controls => draw_controls(&mut c, t, f, model, &k, y, &mut hits),
    }
    if let Some(p) = &model.popup {
        draw_popup(&mut c, t, f, p, model, &k);
        hits = popup_hits(t, p);
        return (c, hits);
    }
    // Two dots tell which side shows, and that there is another.
    let cy = m.h as f32 - d(28.0);
    for (i, side) in [ShadeSide::Notices, ShadeSide::Controls].iter().enumerate() {
        let col = if *side == model.side { k.text } else { k.sub.with_alpha(k.sub.a / 2) };
        c.fill_circle(w / 2.0 + (i as f32 - 0.5) * d(14.0), cy, d(3.0), col);
    }
    (c, hits)
}

fn draw_notices(c: &mut Canvas, t: &Theme, f: &Fonts, model: &Model, k: &Ink, mut y: f32, hits: &mut Vec<(Rect, ShadeAct)>) {
    let m = &t.m;
    let d = |v: f32| m.dp(v);
    let w = m.w as f32;
    let l = model.lang;
    let (x, cw) = (d(12.0), w - d(24.0));
    let pad = d(16.0);
    let bottom = m.h as f32 - d(120.0);
    if model.notices.is_empty() {
        c.text_center(&f.body, l.pick(texts::shade::NO_NOTICES), w / 2.0, y + d(80.0), d(15.0), k.sub);
        return;
    }
    let text_w = cw - pad * 2.0;
    for n in &model.notices {
        let lines = wrap(c, &f.body, &n.text, d(14.0), text_w, 3);
        let mut h = pad + d(18.0) + d(10.0) + d(21.0) + lines.len() as f32 * d(19.0) + pad;
        if n.button.is_some() {
            h += d(44.0);
        }
        if y + h > bottom {
            break;
        }
        let dx = model.swiped.filter(|(id, _)| *id == n.id).map_or(0.0, |(_, dx)| dx as f32);
        let fade = (1.0 - dx.abs() / w).clamp(0.2, 1.0);
        let cx = x + dx;
        let card = k.card.with_alpha((k.card.a as f32 * fade) as u8);
        c.fill_round_rect(cx, y, cw, h, d(22.0), card);
        hits.push((Rect { x, y, w: cw, h }, ShadeAct::Card(n.id)));
        // The app's mark, its name and when it came.
        let mut top = y + pad;
        c.fill_round_rect(cx + pad, top, d(18.0), d(18.0), d(5.0), n.color);
        icons::glyph(c, n.icon, cx + pad + d(9.0), top + d(9.0), d(18.0), Rgba::rgb(255, 255, 255));
        let label = match &n.when {
            Some(at) => format!("Skyward · {at}"),
            None => "Skyward".to_string(),
        };
        c.text(&f.body, &label, cx + pad + d(26.0), top + d(13.5), d(12.5), k.sub, Some(text_w - d(26.0)));
        top += d(18.0) + d(10.0);
        c.text(&f.heading, &n.title, cx + pad, top + d(16.0), d(15.5), k.text, Some(text_w));
        top += d(21.0);
        for line in &lines {
            c.text(&f.body, line, cx + pad, top + d(14.5), d(14.0), k.sub, None);
            top += d(19.0);
        }
        if let Some((label, act)) = &n.button {
            let bw = c.text_width(&f.heading, label, d(14.0)) + d(32.0);
            let r = Rect { x: x + cw - pad - bw, y: top + d(6.0), w: bw, h: d(34.0) };
            c.fill_round_rect(r.x + dx, r.y, r.w, r.h, d(17.0), k.off);
            c.text_center(&f.heading, label, r.x + dx + r.w / 2.0, r.y + r.h / 2.0, d(14.0), k.on);
            hits.push((Rect { x: r.x - d(8.0), y: r.y - d(6.0), w: r.w + d(16.0), h: r.h + d(12.0) }, *act));
        }
        y += h + d(8.0);
    }
    // Clear all, where any may go.
    if model.notices.iter().any(|n| !n.sticky) {
        let (cx, cy, r) = (w / 2.0, y + d(36.0), d(24.0));
        c.fill_circle(cx, cy, r, k.card);
        mark(c, Mark::Close, cx, cy, d(20.0), k.text);
        hits.push((Rect { x: cx - r, y: cy - r, w: r * 2.0, h: r * 2.0 }, ShadeAct::ClearAll));
    }
}

fn draw_controls(c: &mut Canvas, t: &Theme, f: &Fonts, model: &Model, k: &Ink, y: f32, hits: &mut Vec<(Rect, ShadeAct)>) {
    let m = &t.m;
    let d = |v: f32| m.dp(v);
    let w = m.w as f32;
    let (x0, gap) = (d(16.0), d(12.0));
    let col = (w - x0 * 2.0 - gap) / 2.0;
    let tile_h = d(76.0);
    // The big tiles down the left half.
    let mut ty = y;
    for tile in &model.tiles {
        let r = Rect { x: x0, y: ty, w: col, h: tile_h };
        let pressed = model.pressed == Some(tile.act) || (tile.more.is_some() && model.pressed == tile.more);
        let bg = if tile.on { k.on } else { k.off };
        c.fill_round_rect(r.x, r.y, r.w, r.h, d(24.0), bg);
        if pressed {
            c.fill_round_rect(r.x, r.y, r.w, r.h, d(24.0), k.pressed);
        }
        let (fg, sub) = if tile.on { (k.on_text, k.on_text.with_alpha(200)) } else { (k.text, k.sub) };
        let icx = r.x + d(16.0) + d(17.0);
        mark(c, tile.mark, icx, r.y + r.h / 2.0, d(26.0), fg);
        let tx = r.x + d(60.0);
        let max = r.w - d(60.0) - d(10.0);
        c.text(&f.heading, &tile.label, tx, r.y + r.h / 2.0 - d(3.0), d(15.0), fg, Some(max));
        if let Some(s) = &tile.sub {
            c.text(&f.body, s, tx, r.y + r.h / 2.0 + d(16.0), d(12.5), sub, Some(max));
        }
        match tile.more {
            Some(more) => {
                let split = r.w * 0.62;
                hits.push((Rect { x: r.x, y: r.y, w: split, h: r.h }, tile.act));
                hits.push((Rect { x: r.x + split, y: r.y, w: r.w - split, h: r.h }, more));
            }
            None => hits.push((r, tile.act)),
        }
        ty += tile_h + gap;
    }
    // The sliders standing up in the right half, as tall as two tiles.
    let sh = tile_h * 2.0 + gap;
    let sw = (col - gap) / 2.0;
    for (i, (which, glyph, level)) in model.sliders.iter().enumerate() {
        let r = Rect { x: x0 + col + gap + i as f32 * (sw + gap), y, w: sw, h: sh };
        upright(c, r, d(24.0), *level, k.track, Rgba::rgb(255, 255, 255));
        let lit = *level * r.h > d(44.0);
        let col = if lit || !model.dark { Rgba::rgb(0x8a, 0x8a, 0x8e) } else { k.text };
        mark(c, *glyph, r.x + r.w / 2.0, r.y + r.h - d(26.0), d(24.0), col);
        hits.push((r, ShadeAct::Slider(*which)));
    }
    // The round switches, four to a row, each named under it.
    let top = y + sh.max(ty - y - gap) + d(26.0);
    let cell = (w - x0 * 2.0) / 4.0;
    let r = d(28.0);
    for (i, s) in model.switches.iter().enumerate() {
        let (row, colm) = (i / 4, i % 4);
        let cx = x0 + cell * (colm as f32 + 0.5);
        let cy = top + row as f32 * d(100.0) + r;
        c.fill_circle(cx, cy, r, if s.on { k.on } else { k.off });
        if model.pressed == Some(s.act) {
            c.fill_circle(cx, cy, r, k.pressed);
        }
        mark(c, s.mark, cx, cy, d(26.0), if s.on { k.on_text } else { k.text });
        c.text_center_in(&f.body, &s.label, cx, cy + r + d(16.0), d(12.0), k.text, cell - d(4.0));
        hits.push((Rect { x: cx - cell / 2.0, y: cy - r, w: cell, h: r * 2.0 + d(30.0) }, s.act));
    }
}

/// A slider standing up in `r`, its corners rounded to `radius`, lit from
/// its foot `level` of the way up.
/// Where a popup's slider stands and its switch under it.
fn popup_places(t: &Theme, p: &Popup) -> (Rect, Option<(f32, f32, f32)>) {
    let m = &t.m;
    let d = |v: f32| m.dp(v);
    let (w, h) = (m.w as f32, m.h as f32);
    let (sw, sh) = (d(112.0), d(300.0));
    let below = if p.switch.is_some() { d(96.0) } else { 0.0 };
    let top = (h - sh - below) / 2.0 + d(20.0);
    let slider = Rect { x: (w - sw) / 2.0, y: top, w: sw, h: sh };
    let switch = p.switch.map(|_| (w / 2.0, top + sh + d(56.0), d(30.0)));
    (slider, switch)
}

/// The popup's controls; a tap anywhere else puts it away.
fn popup_hits(t: &Theme, p: &Popup) -> Vec<(Rect, ShadeAct)> {
    let m = &t.m;
    let mut hits = vec![(Rect { x: 0.0, y: 0.0, w: m.w as f32, h: m.h as f32 }, ShadeAct::ClosePopup)];
    let (slider, switch) = popup_places(t, p);
    hits.push((slider, ShadeAct::Slider(p.which)));
    if let (Some((cx, cy, r)), Some((_, act))) = (switch, p.switch) {
        hits.push((Rect { x: cx - r, y: cy - r, w: r * 2.0, h: r * 2.0 }, act));
    }
    hits
}

/// A slider brought up on its own over the dimmed control centre: its
/// name and value above it, and its switch under it.
fn draw_popup(c: &mut Canvas, t: &Theme, f: &Fonts, p: &Popup, model: &Model, k: &Ink) {
    let m = &t.m;
    let d = |v: f32| m.dp(v);
    let (w, h) = (m.w as f32, m.h as f32);
    let veil = if model.dark { Rgba::rgb(0, 0, 0).with_alpha(150) } else { Rgba::rgb(236, 236, 240).with_alpha(215) };
    c.fill_rect(0.0, 0.0, w, h, veil);
    let (slider, switch) = popup_places(t, p);
    c.text_center_in(&f.heading, &p.value, w / 2.0, slider.y - d(58.0), d(34.0), k.text, w - d(40.0));
    c.text_center_in(&f.body, &p.title, w / 2.0, slider.y - d(24.0), d(15.0), k.sub, w - d(40.0));
    let track = if model.dark { Rgba::rgb(255, 255, 255).with_alpha(50) } else { Rgba::rgb(0, 0, 0).with_alpha(40) };
    upright(c, slider, d(32.0), p.level, track, Rgba::rgb(255, 255, 255));
    let lit = p.level * slider.h > d(60.0);
    let col = if lit || !model.dark { Rgba::rgb(0x8a, 0x8a, 0x8e) } else { k.text };
    mark(c, p.mark, slider.x + slider.w / 2.0, slider.y + slider.h - d(34.0), d(30.0), col);
    if let (Some((cx, cy, r)), Some((on, act))) = (switch, p.switch) {
        c.fill_circle(cx, cy, r, if on { k.on } else { k.off });
        if model.pressed == Some(act) {
            c.fill_circle(cx, cy, r, k.pressed);
        }
        mark(c, p.mark, cx, cy, d(28.0), if on { k.on_text } else { k.text });
    }
}

fn upright(c: &mut Canvas, r: Rect, radius: f32, level: f32, bg: Rgba, lit: Rgba) {
    let fill_top = r.y + r.h * (1.0 - level.clamp(0.0, 1.0));
    let (y0, y1) = (r.y.floor() as i32, (r.y + r.h).ceil() as i32);
    for py in y0..y1 {
        let cy = py as f32 + 0.5;
        // How far in from each side the rounded corners keep the row.
        let dy = if cy < r.y + radius {
            r.y + radius - cy
        } else if cy > r.y + r.h - radius {
            cy - (r.y + r.h - radius)
        } else {
            0.0
        };
        if dy > radius {
            continue;
        }
        let inset = radius - (radius * radius - dy * dy).max(0.0).sqrt();
        let (left, right) = (r.x + inset, r.x + r.w - inset);
        let row_cov = (cy - r.y).clamp(0.0, 1.0).min((r.y + r.h - cy + 0.5).clamp(0.0, 1.0));
        let color = if cy >= fill_top { lit } else { bg };
        for px in left.floor() as i32..right.ceil() as i32 {
            let x = px as f32 + 0.5;
            let cov = ((x - left + 0.5).clamp(0.0, 1.0)).min((right - x + 0.5).clamp(0.0, 1.0)) * row_cov;
            c.blend(px, py, color, cov);
        }
    }
}

/// `text` broken at spaces into at most `most` lines `max_w` wide, the
/// last cut short with an ellipsis where it runs on.
fn wrap(c: &Canvas, face: &crate::font::Face, text: &str, px: f32, max_w: f32, most: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for para in text.lines() {
        let mut line = String::new();
        for word in para.split(' ') {
            let tried = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if c.text_width(face, &tried, px) <= max_w || line.is_empty() {
                line = tried;
            } else {
                lines.push(std::mem::take(&mut line));
                line = word.to_string();
            }
        }
        lines.push(line);
    }
    if lines.len() > most {
        lines.truncate(most);
        if let Some(last) = lines.last_mut() {
            last.push('…');
        }
    }
    lines
}

/// Draw `mark` in `ink`, its box `s` across centred on (`cx`, `cy`).
fn mark(c: &mut Canvas, mark: Mark, cx: f32, cy: f32, s: f32, ink: Rgba) {
    let p = |x: f32, y: f32| (cx + x * s, cy + y * s);
    let line = |c: &mut Canvas, a: (f32, f32), b: (f32, f32), w: f32| {
        let (a, b) = (p(a.0, a.1), p(b.0, b.1));
        c.line(a.0, a.1, b.0, b.1, w * s, ink);
    };
    match mark {
        Mark::Glyph(icon) => icons::glyph(c, icon, cx, cy, s * 1.15, ink),
        Mark::Torch => {
            c.fill_convex(&[p(-0.30, -0.42), p(0.30, -0.42), p(0.16, -0.10), p(-0.16, -0.10)], ink);
            c.fill_round_rect(cx - 0.16 * s, cy - 0.12 * s, 0.32 * s, 0.56 * s, 0.06 * s, ink);
        }
        Mark::Bolt => {
            c.fill_convex(&[p(0.10, -0.46), p(-0.26, 0.06), p(0.02, 0.06)], ink);
            c.fill_convex(&[p(-0.02, -0.06), p(0.26, -0.06), p(-0.10, 0.46)], ink);
            c.fill_convex(&[p(0.10, -0.46), p(0.02, 0.06), p(-0.02, -0.06)], ink);
        }
        Mark::Moon => {
            // A disc with a disc taken out of its top right.
            let (r1, r2) = (0.36 * s, 0.30 * s);
            let (ox, oy) = (cx + 0.20 * s, cy - 0.16 * s);
            for py in (cy - r1).floor() as i32..(cy + r1).ceil() as i32 {
                for px in (cx - r1).floor() as i32..(cx + r1).ceil() as i32 {
                    let (x, y) = (px as f32 + 0.5, py as f32 + 0.5);
                    let inside = (r1 - (x - cx).hypot(y - cy) + 0.5).clamp(0.0, 1.0);
                    let outside = ((x - ox).hypot(y - oy) - r2 + 0.5).clamp(0.0, 1.0);
                    c.blend(px, py, ink, inside * outside);
                }
            }
        }
        Mark::Sun => {
            c.fill_circle(cx, cy, 0.17 * s, ink);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::FRAC_PI_4;
                line(c, (a.cos() * 0.30, a.sin() * 0.30), (a.cos() * 0.42, a.sin() * 0.42), 0.08);
            }
        }
        Mark::Vibrate => {
            c.stroke_round_rect(cx - 0.15 * s, cy - 0.30 * s, 0.30 * s, 0.60 * s, 0.07 * s, 0.07 * s, ink);
            for side in [-1.0f32, 1.0] {
                line(c, (side * 0.27, -0.16), (side * 0.27, 0.16), 0.07);
                line(c, (side * 0.39, -0.08), (side * 0.39, 0.08), 0.07);
            }
        }
        Mark::Shot => {
            for (sx, sy) in [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                line(c, (sx * 0.36, sy * 0.36), (sx * 0.14, sy * 0.36), 0.08);
                line(c, (sx * 0.36, sy * 0.36), (sx * 0.36, sy * 0.14), 0.08);
            }
        }
        Mark::Close => {
            line(c, (-0.28, -0.28), (0.28, 0.28), 0.08);
            line(c, (0.28, -0.28), (-0.28, 0.28), 0.08);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::testing::*;

    /// Pull the shade down from `x` on the status bar, and let it settle.
    fn pull(app: &mut App, f: &Fonts, x: f32, now: u64) -> u64 {
        let m = app.full_theme().m;
        let y0 = m.status_cy;
        app.touch(Touch::Down(0, x, y0), f, now);
        for k in 1..=10 {
            app.touch(Touch::Move(0, x, y0 + m.dp(30.0) * k as f32), f, now + k * 16);
        }
        app.touch(Touch::Up(0), f, now + 176);
        let mut at = now + 176;
        while app.shade.as_ref().is_some_and(|s| s.moving(at)) {
            at += 16;
            app.tick(at);
        }
        at
    }

    fn drawn(app: &mut App, f: &Fonts, i: &DeviceInfo, now: u64) -> Canvas {
        let mut out = Canvas::new(app.w, app.h);
        app.compose(&mut out, f, i, "12:00", now);
        if let Ok(dir) = std::env::var("SKYWARD_SHADE_PNG") {
            let side = app.shade.as_ref().map_or("none", |s| if s.side == ShadeSide::Notices { "notices" } else { "controls" });
            let path = format!("{dir}/shade-{side}-{}.png", if app.state.dark { "dark" } else { "light" });
            out.write_png(std::fs::File::create(path).unwrap()).unwrap();
        }
        out
    }

    #[test]
    fn the_left_of_the_status_bar_pulls_the_notifications_and_the_right_the_controls() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Home, W, H, PPD);
        app.set_now(1_781_550_465);
        app.state.adb = true;
        app.state.wireless_adb = true;
        app.state.torch = Some(false);
        app.report("The drive was taken out", 0);
        let at = pull(&mut app, &f, W as f32 * 0.2, 1000);
        assert_eq!(app.shade.as_ref().map(|s| (s.side, s.to)), Some((ShadeSide::Notices, 1.0)));
        drawn(&mut app, &f, &i, at);
        let ids: Vec<NoticeId> = app.notices().iter().map(|n| n.id).collect();
        assert_eq!(ids[0], NoticeId::WirelessAdb, "wireless debugging comes first, and stays");
        assert!(ids.iter().any(|id| matches!(id, NoticeId::Report(_))));
        // Back puts it away.
        app.key(Key::Back, at + 10);
        let mut now = at + 10;
        while app.shade.is_some() {
            now += 16;
            app.tick(now);
        }
        let at = pull(&mut app, &f, W as f32 * 0.8, now + 100);
        assert_eq!(app.shade.as_ref().map(|s| s.side), Some(ShadeSide::Controls));
        drawn(&mut app, &f, &i, at);
        app.state.dark = true;
        drawn(&mut app, &f, &i, at);
    }

    #[test]
    fn the_torch_switch_lights_the_flashlight() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Home, W, H, PPD);
        app.state.torch = Some(false);
        let at = pull(&mut app, &f, W as f32 * 0.8, 1000);
        drawn(&mut app, &f, &i, at);
        let hits = app.shade.as_ref().and_then(|s| s.art.as_ref()).map(|(_, _, h)| h.clone()).unwrap();
        let r = hits.iter().find(|(_, a)| *a == ShadeAct::Torch).unwrap().0;
        let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        app.touch(Touch::Down(0, x, y), &f, at + 10);
        let fx = app.touch(Touch::Up(0), &f, at + 60);
        assert!(fx.contains(&Effect::Torch(true)));
        assert_eq!(app.state.torch, Some(true));
    }

    #[test]
    fn the_torch_held_down_brings_its_slider_up_and_the_slider_lights_it() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Home, W, H, PPD);
        app.state.torch = Some(false);
        app.state.can_stop_charging = true;
        let at = pull(&mut app, &f, W as f32 * 0.8, 1000);
        drawn(&mut app, &f, &i, at);
        let hits = |app: &App| app.shade.as_ref().and_then(|s| s.art.as_ref()).map(|(_, _, h)| h.clone()).unwrap();
        let r = hits(&app).iter().find(|(_, a)| *a == ShadeAct::Torch).unwrap().0;
        let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        app.touch(Touch::Down(0, x, y), &f, at + 10);
        let due = app.deadline(at + 20).expect("a hold is waited for");
        assert!(due <= at + 10 + LONG_PRESS_MS);
        app.tick(at + 10 + LONG_PRESS_MS);
        app.touch(Touch::Up(0), &f, at + 600);
        assert_eq!(app.shade.as_ref().and_then(|s| s.popup), Some(Slider::Torch));
        assert_eq!(app.state.torch, Some(false), "holding it down does not light it");
        if let Ok(dir) = std::env::var("SKYWARD_SHADE_PNG") {
            let mut out = Canvas::new(app.w, app.h);
            app.compose(&mut out, &f, &i, "12:00", at + 700);
            out.write_png(std::fs::File::create(format!("{dir}/shade-popup.png")).unwrap()).unwrap();
        } else {
            drawn(&mut app, &f, &i, at + 700);
        }
        // Dragged down the slider, the flashlight lights, dimmer.
        let r = hits(&app).iter().find(|(_, a)| *a == ShadeAct::Slider(Slider::Torch)).unwrap().0;
        app.touch(Touch::Down(0, r.x + r.w / 2.0, r.y + r.h * 0.2), &f, at + 800);
        app.touch(Touch::Move(0, r.x + r.w / 2.0, r.y + r.h * 0.6), &f, at + 830);
        app.touch(Touch::Up(0), &f, at + 860);
        assert_eq!(app.state.torch, Some(true));
        assert!((app.state.torch_level - 0.6).abs() < 0.02, "{}", app.state.torch_level);
        if let Ok(dir) = std::env::var("SKYWARD_SHADE_PNG") {
            let mut out = Canvas::new(app.w, app.h);
            app.compose(&mut out, &f, &i, "12:00", at + 870);
            out.write_png(std::fs::File::create(format!("{dir}/shade-popup-lit.png")).unwrap()).unwrap();
        }
        // Back puts the slider away, and the shade stays.
        app.key(Key::Back, at + 900);
        assert!(app.shade.as_ref().is_some_and(|s| s.popup.is_none() && s.to > 0.0));
        // The charge limit's switch turns it off, and on again where it was.
        app.state.charge_stop = Some(85);
        drawn(&mut app, &f, &i, at + 1000);
        app.shade_act(ShadeAct::ChargeLimit, at + 1000);
        assert_eq!(app.state.charge_stop, None);
        app.shade_act(ShadeAct::ChargeLimit, at + 1100);
        assert_eq!(app.state.charge_stop, Some(85));
    }

    #[test]
    fn a_card_swiped_across_goes_but_wireless_debugging_stays() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Home, W, H, PPD);
        app.state.adb = true;
        app.state.wireless_adb = true;
        app.state.file_transfer = false;
        app.report("Something failed", 0);
        let at = pull(&mut app, &f, W as f32 * 0.2, 1000);
        drawn(&mut app, &f, &i, at);
        let hits = app.shade.as_ref().and_then(|s| s.art.as_ref()).map(|(_, _, h)| h.clone()).unwrap();
        for id in [NoticeId::WirelessAdb, NoticeId::Report(1)] {
            let r = hits.iter().find(|(_, a)| *a == ShadeAct::Card(id)).unwrap().0;
            let y = r.y + app.full_theme().m.dp(20.0);
            app.touch(Touch::Down(0, r.x + r.w * 0.2, y), &f, at + 10);
            for k in 1..=8 {
                app.touch(Touch::Move(0, r.x + r.w * 0.2 + k as f32 * r.w * 0.1, y), &f, at + 10 + k * 16);
            }
            app.touch(Touch::Up(0), &f, at + 200);
            drawn(&mut app, &f, &i, at + 210);
        }
        let ids: Vec<NoticeId> = app.notices().iter().map(|n| n.id).collect();
        assert_eq!(ids, vec![NoticeId::WirelessAdb]);
    }
}

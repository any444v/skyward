//! Testing the phone's parts: the panel shown in plain colours, the
//! touchscreen as a grid each finger fills, and the keys as they are
//! pressed, each over the whole screen; the motor, the flashlight and the
//! notification light from the page itself.

use super::*;

/// The colours the panel is shown in, one after another.
const COLOURS: [Rgba; 6] = [
    Rgba::rgb(255, 0, 0),
    Rgba::rgb(0, 255, 0),
    Rgba::rgb(0, 0, 255),
    Rgba::rgb(255, 255, 255),
    Rgba::rgb(128, 128, 128),
    Rgba::rgb(0, 0, 0),
];

/// The notification light's colours, as the runtime is told them: off,
/// then red, green and blue.
pub const LED_COLOURS: u8 = 4;

/// A test of the page's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HwItem {
    Colours,
    Touch,
    Keys,
    Vibration,
    Torch,
    Led,
}

/// A test over the whole screen, and how far it has come.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum HwRun {
    /// The panel in one of [`COLOURS`].
    Colours(usize),
    /// The grid's cells, those a finger has gone over filled.
    Touch { cols: usize, rows: usize, filled: Vec<bool> },
    /// The keys pressed so far: power, volume up, volume down.
    Keys([bool; 3]),
}

impl App {
    /// Start a test, or do what the page's row does at once.
    pub(super) fn hw_test(&mut self, item: HwItem) -> Vec<Effect> {
        let m = self.full_theme().m;
        match item {
            HwItem::Colours => self.hw = Some(HwRun::Colours(0)),
            HwItem::Touch => {
                let cols = 8;
                let cell = m.w as f32 / cols as f32;
                let rows = (m.h as f32 / cell).round().max(1.0) as usize;
                self.hw = Some(HwRun::Touch { cols, rows, filled: vec![false; cols * rows] });
            }
            HwItem::Keys => self.hw = Some(HwRun::Keys([false; 3])),
            HwItem::Vibration => return vec![Effect::Ticks],
            HwItem::Torch => {
                if let Some(on) = &mut self.state.torch {
                    *on = !*on;
                    let on = *on;
                    self.refresh();
                    return vec![Effect::Torch(on)];
                }
            }
            HwItem::Led => {
                if let Some(colour) = &mut self.state.led {
                    *colour = (*colour + 1) % LED_COLOURS;
                    let colour = *colour;
                    self.refresh();
                    return vec![Effect::Led(colour)];
                }
            }
        }
        self.dirty = true;
        Vec::new()
    }

    pub fn hw_running(&self) -> bool {
        self.hw.is_some()
    }

    /// A finger during a test over the whole screen: a tap shows the next
    /// colour, or ends the keys' test; a finger fills the grid's cells it
    /// goes over, and the test ends once all are.
    pub(super) fn hw_touch(&mut self, ev: Touch, now: u64) -> bool {
        let (w, h) = (self.w as f32, self.h as f32);
        let Some(run) = &mut self.hw else { return false };
        match (run, ev) {
            (HwRun::Colours(i), Touch::Up(_)) => {
                *i += 1;
                if *i >= COLOURS.len() {
                    self.hw = None;
                }
            }
            (HwRun::Keys(_), Touch::Up(_)) => self.hw = None,
            (HwRun::Touch { cols, rows, filled }, Touch::Down(_, x, y) | Touch::Move(_, x, y)) => {
                let col = ((x / w * *cols as f32) as usize).min(*cols - 1);
                let row = ((y / h * *rows as f32) as usize).min(*rows - 1);
                filled[row * *cols + col] = true;
                if filled.iter().all(|&f| f) {
                    self.hw = None;
                    let said = self.state.lang.pick(texts::hw_test::TOUCH_PASSED);
                    self.say(said, now);
                }
            }
            _ => {}
        }
        self.dirty = true;
        true
    }

    /// A key during a test over the whole screen: the keys' test marks it,
    /// and any other test ends.
    pub(super) fn hw_key(&mut self, key: Key) -> bool {
        let Some(run) = &mut self.hw else { return false };
        match run {
            HwRun::Keys(seen) => match key {
                Key::Power => seen[0] = true,
                Key::VolumeUp => seen[1] = true,
                Key::VolumeDown => seen[2] = true,
                Key::Back => self.hw = None,
            },
            _ => self.hw = None,
        }
        self.button = Some((key, Press::Spent));
        self.dirty = true;
        true
    }

    /// Draw the test over the whole screen.
    pub(super) fn compose_hw(&self, out: &mut Canvas, f: &Fonts) {
        let t = self.full_theme();
        let (m, l) = (&t.m, self.state.lang);
        let (w, h) = (m.w as f32, m.h as f32);
        let Some(run) = &self.hw else { return };
        match run {
            HwRun::Colours(i) => out.clear(COLOURS[*i]),
            HwRun::Touch { cols, rows, filled } => {
                out.clear(Rgba::rgb(0, 0, 0));
                let (cw, ch) = (w / *cols as f32, h / *rows as f32);
                for r in 0..*rows {
                    for c in 0..*cols {
                        let (x, y) = (c as f32 * cw, r as f32 * ch);
                        if filled[r * cols + c] {
                            out.fill_rect(x, y, cw, ch, Rgba::rgb(0x30, 0xb1, 0x5b));
                        }
                        out.stroke_round_rect(x, y, cw, ch, 0.0, m.dp(1.0), Rgba::rgb(90, 90, 90));
                    }
                }
                let left = filled.iter().filter(|&&f| !f).count();
                out.text_center(&f.body, &texts::hw_test::cells_left(l, left), w / 2.0, h / 2.0 - m.dp(12.0), m.dp(16.0), Rgba::rgb(255, 255, 255));
                out.text_center(&f.body, l.pick(texts::hw_test::KEY_ENDS), w / 2.0, h / 2.0 + m.dp(14.0), m.dp(13.0), Rgba::rgb(200, 200, 200));
            }
            HwRun::Keys(seen) => {
                out.clear(t.pal.bg);
                let names = [texts::hw_test::POWER_KEY, texts::hw_test::VOLUME_UP, texts::hw_test::VOLUME_DOWN];
                let top = h / 2.0 - m.dp(120.0);
                out.text_center(&f.heading, l.pick(texts::hw_test::PRESS_KEYS), w / 2.0, top, m.dp(18.0), t.pal.text);
                for (k, (name, on)) in names.iter().zip(seen).enumerate() {
                    let y = top + m.dp(56.0) + k as f32 * m.dp(64.0);
                    let col = if *on { Rgba::rgb(0x30, 0xb1, 0x5b) } else { t.pal.card };
                    out.fill_round_rect(m.margin, y, w - m.margin * 2.0, m.dp(52.0), m.dp(16.0), col);
                    let ink = if *on { Rgba::rgb(255, 255, 255) } else { t.pal.text };
                    out.text_center(&f.heading, l.pick(*name), w / 2.0, y + m.dp(26.0), m.dp(16.0), ink);
                }
                out.text_center(&f.body, l.pick(texts::hw_test::TAP_ENDS), w / 2.0, top + m.dp(56.0) + 3.0 * m.dp(64.0) + m.dp(24.0), m.dp(13.0), t.pal.subtitle);
            }
        }
    }
}

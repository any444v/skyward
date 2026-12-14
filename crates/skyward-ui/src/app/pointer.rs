//! A mouse and a keyboard plugged in by USB, for a phone whose touchscreen
//! does not work: the mouse's button is a finger where its pointer is, and
//! the keyboard types where the page takes text and works the keys
//! elsewhere.

use super::*;

/// The finger a mouse's button is, apart from any on the touchscreen.
pub const MOUSE_FINGER: u32 = 1000;

/// How far a page scrolls for a notch of a mouse's wheel, in dp.
const NOTCH_DP: f32 = 72.0;

/// The rows of the terminal or the editor a notch of a wheel scrolls.
const NOTCH_ROWS: isize = 3;

/// A key of a keyboard plugged in by USB, as the pages take it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Board {
    /// A character, cased as typed.
    Char(char),
    /// A character typed with Ctrl held.
    Ctrl(char),
    Backspace,
    Enter,
    Tab,
    Esc,
    Up,
    Down,
    Left,
    Right,
}

impl App {
    /// Where the mouse's pointer is, drawn over the page; none once the
    /// mouse is taken out.
    pub fn point(&mut self, at: Option<(f32, f32)>, now: u64) {
        if self.pointer != at {
            self.pointer = at;
            self.dirty = true;
        }
        if at.is_some() {
            match self.display_on {
                true => self.stir(now),
                false => self.wake(now),
            }
        }
    }

    /// A mouse's wheel turned `notches` up (or down, below zero): the page
    /// scrolls as the keys scroll it, the terminal and the editor by rows.
    pub fn wheel(&mut self, notches: i32, now: u64) {
        if !self.display_on {
            self.wake(now);
            return;
        }
        self.stir(now);
        if matches!(self.screen(), Screen::Terminal | Screen::Editor) {
            self.scroll_rows(notches as isize * NOTCH_ROWS);
            return;
        }
        let step = self.theme().m.dp(NOTCH_DP);
        let target = (self.resting() - notches as f32 * step).clamp(0.0, self.max_scroll());
        self.seek_to(target, now);
    }

    /// Whether the page drawn types what its keyboard is pressed for.
    fn takes_text(&self) -> bool {
        self.pane_frame(self.focus_pane()).is_some_and(|f| f.hits.iter().any(|h| matches!(h.action, Action::Type(_))))
    }

    /// A key of a keyboard going down, or coming back up: on a page with a
    /// keyboard of its own it types; elsewhere the arrows and Tab move the
    /// light as the volume keys do, Enter and Space press what it is on as
    /// the power key does, and Esc goes back.
    pub fn board(&mut self, key: Board, down: bool, now: u64) -> Vec<Effect> {
        let typing = self.display_on && self.takes_text();
        if typing && self.screen() == Screen::Terminal {
            let term = match key {
                Board::Esc => Some(TermKey::Esc),
                Board::Tab => Some(TermKey::Tab),
                Board::Up => Some(TermKey::Up),
                Board::Down => Some(TermKey::Down),
                Board::Left => Some(TermKey::Left),
                Board::Right => Some(TermKey::Right),
                _ => None,
            };
            if let Some(term) = term {
                return if down { self.board_act(Action::TermKey(term), now) } else { Vec::new() };
            }
            if let (Board::Ctrl(c), true) = (key, down) {
                let mut fx = self.board_act(Action::TermKey(TermKey::Ctrl), now);
                fx.extend(self.board_act(Action::Type(Cap::Char(c.to_ascii_lowercase())), now));
                return fx;
            }
        }
        if typing {
            let cap = match key {
                Board::Char(' ') => Some(Cap::Space),
                Board::Char(c) => Some(Cap::Char(c)),
                Board::Backspace => Some(Cap::Backspace),
                Board::Enter => Some(Cap::Enter),
                _ => None,
            };
            if let Some(cap) = cap {
                return if down { self.board_act(Action::Type(cap), now) } else { Vec::new() };
            }
        }
        let button = match key {
            Board::Up | Board::Left => Key::VolumeUp,
            Board::Down | Board::Right | Board::Tab => Key::VolumeDown,
            Board::Enter | Board::Char(' ') => Key::Power,
            Board::Esc | Board::Backspace => Key::Back,
            Board::Char(_) | Board::Ctrl(_) => return Vec::new(),
        };
        match down {
            // A keyboard has no screenshot chord: a key does its own work
            // at once, rather than waiting for a partner.
            true => {
                let mut fx = self.key(button, now);
                fx.extend(self.let_chord_go(now));
                fx
            }
            false => self.key_up(button, now),
        }
    }

    /// What a key typed does, as a tap on the screen's keyboard would.
    fn board_act(&mut self, action: Action, now: u64) -> Vec<Effect> {
        self.stir(now);
        self.act(action, now)
    }

    /// The pointer, an arrow with a dark edge, over what `out` shows.
    pub(super) fn draw_pointer(&self, out: &mut Canvas) {
        let Some((x, y)) = self.pointer else { return };
        let u = self.theme().m.dp(1.0);
        let arrow = |grow: f32| -> Vec<(f32, f32)> {
            [(0.0, 0.0), (0.0, 17.0), (4.5, 13.0), (7.5, 19.5), (10.0, 18.5), (7.0, 12.0), (12.5, 12.0)]
                .iter()
                .map(|&(px, py)| (x + (px - grow * 0.4) * u * 1.2, y + (py - grow * 0.6) * u * 1.2))
                .collect()
        };
        fill_polygon(out, &arrow(1.6), Rgba::rgb(0, 0, 0), 1.6 * u);
        fill_polygon(out, &arrow(0.0), Rgba::rgb(255, 255, 255), 0.0);
    }
}

/// Fill the polygon through `pts`, which may be concave, as fans of
/// triangles from its first point, with an edge `edge` wide around it.
fn fill_polygon(out: &mut Canvas, pts: &[(f32, f32)], color: Rgba, edge: f32) {
    for w in pts[1..].windows(2) {
        out.fill_convex(&[pts[0], w[0], w[1]], color);
    }
    if edge > 0.0 {
        for (k, &a) in pts.iter().enumerate() {
            let b = pts[(k + 1) % pts.len()];
            out.line(a.0, a.1, b.0, b.1, edge, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::testing::*;

    #[test]
    fn a_mouse_button_taps_where_the_pointer_is() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Settings, &f, &i);
        let (x, y) = spot(&mut app, &f, &i, Action::Toggle(Switch::Vibrate));
        app.point(Some((x, y)), 0);
        assert!(app.take_dirty(), "the pointer is drawn where it went");
        app.frame(&f, &i);
        let before = app.state.vibrate;
        app.touch(Touch::Down(MOUSE_FINGER, x, y), &f, 10);
        app.touch(Touch::Up(MOUSE_FINGER), &f, 60);
        assert_ne!(app.state.vibrate, before, "the click is a tap");
    }

    #[test]
    fn a_keyboard_types_into_a_field_and_works_the_keys_elsewhere() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Search, &f, &i);
        app.frame(&f, &i);
        for c in "wi".chars() {
            app.board(Board::Char(c), true, 0);
            app.board(Board::Char(c), false, 0);
        }
        app.board(Board::Char('x'), true, 0);
        app.board(Board::Backspace, true, 0);
        assert_eq!(app.state.search.as_str(), "wi");
        let mut app = opened(Screen::Settings, &f, &i);
        app.frame(&f, &i);
        app.board(Board::Down, true, 0);
        app.board(Board::Down, false, 0);
        assert!(app.keys, "an arrow lights a control as a volume key does");
        app.board(Board::Esc, true, 0);
        app.board(Board::Esc, false, 0);
        app.frame(&f, &i);
        assert_ne!(app.screen(), Screen::Settings, "Esc goes back");
    }

    #[test]
    fn a_wheel_scrolls_the_page() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Settings, &f, &i);
        app.frame(&f, &i);
        app.wheel(-3, 0);
        assert!(app.resting() > 0.0, "a wheel turned down scrolls the page down");
        app.wheel(30, 0);
        assert_eq!(app.resting(), 0.0, "and up no further than its top");
    }
}

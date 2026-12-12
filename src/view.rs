use crate::{
    calculator::Calculation,
    catalog::*,
    paint::{Canvas, rect},
    search::{FILTERS, Hit},
};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
pub const W: f32 = 692.;
pub const H: f32 = 78.;
pub const ROW: f32 = 58.;
pub const LIST: f32 = 124.;
pub const KEYS: [&str; 4] = [
    "Alt + Space",
    "Alt + Shift + Space",
    "Ctrl + Alt + L",
    "Ctrl + Shift + L",
];
pub const THEMES: [&str; 3] = ["System", "Light", "Dark"];
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Act {
    Dismiss,
    Settings,
    Theme(usize),
    Tint(usize),
    Shortcut,
    Start,
    Rebuild,
    Quit,
    Scope(usize),
    Open(usize),
    Input,
    Clear,
    CopyAnswer,
}
pub enum CopyStatus {
    Ready,
    Copied,
    Busy,
}
pub struct Panel {
    pub copy_status: CopyStatus,
    pub calculation: Option<Calculation>,
    pub query: String,
    pub caret: usize,
    pub selected: bool,
    pub list: Vec<Hit>,
    pub row: usize,
    pub first: usize,
    pub scope: usize,
    pub prefs: bool,
    pub theme: usize,
    pub tint: usize,
    pub shortcut: usize,
    pub dark: bool,
    pub startup: bool,
    pub registered: bool,
    pub glass: bool,
    pub status: String,
    pub note: String,
    pub waiting: bool,
    pub hover: Option<Act>,
    pub rows: usize,
    pub targets: Vec<(D2D_RECT_F, Act)>,
    pub cursor_on: bool,
    pub offset: usize,
}
impl Default for Panel {
    fn default() -> Self {
        Self {
            copy_status: CopyStatus::Ready,
            calculation: None,
            query: String::new(),
            caret: 0,
            selected: false,
            list: vec![],
            row: 0,
            first: 0,
            scope: 0,
            prefs: false,
            theme: 0,
            tint: 1,
            shortcut: 0,
            dark: false,
            startup: false,
            registered: false,
            glass: true,
            status: "Loading apps…".into(),
            note: String::new(),
            waiting: false,
            hover: None,
            rows: 7,
            targets: vec![],
            cursor_on: true,
            offset: 0,
        }
    }
}
impl Panel {
    pub fn height(&self) -> f32 {
        if self.prefs {
            458.
        } else if self.calculation.is_some() {
            H + 102.
        } else if self.query.trim().is_empty() {
            H + if !self.note.is_empty() || !self.registered {
                38.
            } else {
                0.
            }
        } else {
            LIST + if self.list.is_empty() {
                120.
            } else {
                ROW * (self.rows.min(self.list.len()) as f32)
            } + 48.
        }
    }
    pub fn at(&self, x: f32, y: f32) -> Option<Act> {
        self.targets
            .iter()
            .rev()
            .find(|(r, _)| x >= r.left && y >= r.top && x < r.right && y < r.bottom)
            .map(|t| t.1)
    }
    pub fn draw(&mut self, g: &mut Canvas) {
        self.targets.clear();
        let h = self.height();
        let (fg, sub, accent) = if self.dark {
            (0xf5f8fa, 0xb8c4d1, 0x62e3d1)
        } else {
            (0x172333, 0x4e6072, 0x00685e)
        };
        let line = |y: f32| g.fill(rect(18., y, W - 36., 1.), 0., fg, 0.11);
        let hot = self.hover;
        let mut button = |g: &mut Canvas,
                          x: f32,
                          y: f32,
                          w: f32,
                          h: f32,
                          label: &str,
                          action: Act,
                          active: bool,
                          glyph: bool| {
            let r = rect(x, y, w, h);
            self.targets.push((r, action));
            if active || hot == Some(action) {
                g.fill(
                    r,
                    8.,
                    if active { accent } else { fg },
                    if active { 0.16 } else { 0.08 },
                )
            }
            let color = if active {
                accent
            } else if hot == Some(action) {
                fg
            } else {
                sub
            };
            if glyph {
                g.text(label, r, 17, 2, color)
            } else {
                let pad = ((w - g.measure(label, 13, 1)) / 2.).max(2.);
                g.text(label, rect(x + pad, y, w - pad, h), 13, 1, color)
            }
        };
        if self.prefs {
            line(67.);
            button(
                g,
                16.,
                15.,
                38.,
                38.,
                "\u{e72b}",
                Act::Settings,
                false,
                true,
            );
            g.text("Settings", rect(65., 0., 240., 68.), 22, 1, fg);
            g.text("LUMEN", rect(W - 78., 0., 66., 68.), 12, 1, sub);
            for (i, (title, hint)) in [
                ("Appearance", "Choose a theme or follow Windows"),
                ("Glass", "Adjust how much of the desktop shows through"),
                (
                    "Global shortcut",
                    "Select to cycle through available shortcuts",
                ),
                ("Launch at sign-in", "Start quietly in the system tray"),
                ("Search index", ""),
            ]
            .into_iter()
            .enumerate()
            {
                let y = 76. + i as f32 * 65.;
                g.text(title, rect(26., y + 6., 300., 24.), 15, 1, fg);
                g.text(
                    if i == 4 { &self.status } else { hint },
                    rect(26., y + 30., if i == 4 { 490. } else { 377. }, 21.),
                    12,
                    0,
                    sub,
                );
                if i < 2 {
                    g.fill(rect(408., y + 11., 260., 40.), 10., fg, 0.055);
                    let labels = if i == 0 {
                        THEMES
                    } else {
                        ["Clear", "Frost", "Solid"]
                    };
                    for (j, label) in labels.into_iter().enumerate() {
                        let (act, on) = if i == 0 {
                            (Act::Theme(j), self.theme == j)
                        } else {
                            (Act::Tint(j), self.tint == j)
                        };
                        button(
                            g,
                            411. + j as f32 * 85.,
                            y + 14.,
                            84.,
                            34.,
                            label,
                            act,
                            on,
                            false,
                        );
                    }
                } else if i == 2 {
                    button(
                        g,
                        470.,
                        y + 13.,
                        196.,
                        36.,
                        KEYS[self.shortcut],
                        Act::Shortcut,
                        true,
                        false,
                    );
                } else if i == 3 {
                    button(
                        g,
                        589.,
                        y + 13.,
                        77.,
                        36.,
                        if self.startup { "On" } else { "Off" },
                        Act::Start,
                        self.startup,
                        false,
                    )
                } else {
                    button(
                        g,
                        544.,
                        y + 13.,
                        122.,
                        36.,
                        "Rebuild index",
                        Act::Rebuild,
                        true,
                        false,
                    );
                }
            }
            g.fill(rect(20., 402., W - 40., 1.), 0., fg, 0.11);
            let msg = if !self.note.is_empty() {
                &self.note
            } else if !self.registered {
                "Shortcut unavailable. Choose a different combination."
            } else {
                "Lumen   ·   Local search for Windows"
            };
            g.text(msg, rect(26., 403., 515., 54.), 13, 0, sub);
            button(
                g,
                553.,
                412.,
                115.,
                36.,
                "Quit Lumen",
                Act::Quit,
                false,
                false,
            );
            return;
        }
        line(H - 1.);
        button(
            g,
            W - 56.,
            20.,
            38.,
            38.,
            "\u{e713}",
            Act::Settings,
            false,
            true,
        );
        if self.query.is_empty() {
            button(
                g,
                W - 98.,
                20.,
                38.,
                38.,
                if self.dark { "\u{e706}" } else { "\u{e708}" },
                Act::Theme(if self.dark { 1 } else { 2 }),
                false,
                true,
            )
        } else {
            button(
                g,
                W - 98.,
                20.,
                38.,
                38.,
                "\u{e894}",
                Act::Clear,
                false,
                true,
            )
        }
        g.lens(34., 36., accent);
        let text_area = rect(67., 0., W - 176., H);
        self.targets.push((text_area, Act::Input));
        let mut start = 0;
        if g.measure(&self.query[..self.caret], 24, 0) > text_area.right - text_area.left - 6. {
            for (i, _) in self
                .query
                .char_indices()
                .rev()
                .filter(|(i, _)| *i < self.caret)
            {
                if g.measure(&self.query[i..self.caret], 24, 0)
                    > text_area.right - text_area.left - 6.
                {
                    break;
                }
                start = i;
            }
        }
        self.offset = start;
        let before = g.measure(&self.query[start..self.caret], 24, 0);
        if self.selected {
            g.fill(
                rect(65., 21., (before + 5.).min(520.), 36.),
                4.,
                accent,
                0.25,
            )
        }
        if self.query.is_empty() {
            g.text(
                "Search apps, files and folders",
                rect(70., 0., 505., H),
                23,
                0,
                sub,
            )
        } else {
            g.text(&self.query[start..], text_area, 24, 0, fg)
        }
        if self.cursor_on && !self.selected {
            g.fill(rect(67. + before, 24., 1.7, 31.), 0.7, accent, 1.)
        }
        if self.query.trim().is_empty() {
            if h > H {
                g.text(
                    if self.note.is_empty() {
                        "Shortcut unavailable. Open Settings to change it."
                    } else {
                        &self.note
                    },
                    rect(26., H, 630., 37.),
                    13,
                    0,
                    sub,
                )
            }
            return;
        }
        if let Some(calc) = &self.calculation {
            let icon = rect(22., H + 29., 44., 44.);
            g.fill(icon, 12., accent, 0.12);
            g.text("\u{e8ef}", icon, 22, 2, accent);
            let (label, value, size) = match calc {
                Calculation::Answer(answer) => ("Calculator", answer.as_str(), 31),
                Calculation::Error(err) => ("Calculator", *err, 19),
                Calculation::Pending => ("Calculator", "Finish the expression", 18),
            };
            g.text(label, rect(83., H + 17., 222., 22.), 13, 1, sub);
            let mut font = size;
            while font > 13 && g.measure(value, font, 1) > 421. {
                font -= 1;
            }
            g.text(value, rect(82., H + 38., 425., 45.), font, 1, fg);
            if matches!(calc, Calculation::Answer(_)) {
                let target = rect(W - 141., H + 21., 116., 38.);
                self.targets.push((target, Act::CopyAnswer));
                let hover = hot == Some(Act::CopyAnswer);
                g.fill(target, 10., accent, if hover { 0.22 } else { 0.13 });
                g.border(target, 10., accent, if hover { 0.55 } else { 0.24 });
                let (glyph, text, hint) = match self.copy_status {
                    CopyStatus::Copied => ("\u{e73e}", "Copied", "Ctrl+C or Enter"),
                    CopyStatus::Busy => ("\u{e72c}", "Retry", "Clipboard busy"),
                    CopyStatus::Ready => ("\u{e8c8}", "Copy", "Ctrl+C or Enter"),
                };
                let x = target.left + (116. - 24. - g.measure(text, 14, 1)) / 2.;
                g.text(glyph, rect(x, target.top, 17., 38.), 15, 2, accent);
                g.text(text, rect(x + 24., target.top, 68., 38.), 14, 1, accent);
                let width = g.measure(hint, 12, 0);
                g.text(
                    hint,
                    rect(W - 83. - width / 2., H + 63., width + 4., 21.),
                    12,
                    0,
                    sub,
                );
            }
            return;
        }
        for (i, label) in FILTERS.into_iter().enumerate() {
            let r = rect([14., 72., 144., 212.][i], 87., [52., 66., 62., 82.][i], 28.);
            let a = Act::Scope(i);
            self.targets.push((r, a));
            let on = self.scope == i;
            if on || hot == Some(a) {
                g.fill(
                    r,
                    14.,
                    if on { accent } else { fg },
                    if on { 0.15 } else { 0.07 },
                )
            }
            let inset = (r.right - r.left - g.measure(label, 13, 1)) / 2.;
            g.text(
                label,
                rect(r.left + inset, r.top, 70., 28.),
                13,
                1,
                if on { accent } else { sub },
            );
        }
        let count = match self.list.len() {
            _ if self.waiting => "Searching…".into(),
            100 => "Top 100".into(),
            1 => "1 result".into(),
            n => format!("{n} results"),
        };
        let tw = g.measure(&count, 12, 0);
        g.text(&count, rect(W - 26. - tw, 85., tw + 4., 32.), 12, 0, sub);
        if self.list.is_empty() {
            let (a, b) = if self.waiting {
                ("Searching…", "")
            } else {
                ("No matches", "Try a shorter name or another category.")
            };
            for (s, y, size, style, c) in [(a, 150., 17, 1, fg), (b, 178., 14, 0, sub)] {
                let tw = g.measure(s, size, style);
                g.text(s, rect((W - tw) / 2., y, tw + 5., 28.), size, style, c)
            }
        }
        for (i, item) in self
            .list
            .iter()
            .enumerate()
            .skip(self.first)
            .take(self.rows)
        {
            let y = LIST + (i - self.first) as f32 * ROW;
            let a = Act::Open(i);
            let r = rect(11., y, W - 22., ROW - 2.);
            self.targets.push((r, a));
            if self.row == i {
                g.fill(r, 10., accent, if self.dark { 0.16 } else { 0.12 });
                g.fill(rect(12., y + 14., 3., 28.), 1.5, accent, 1.);
            } else if hot == Some(a) {
                g.fill(r, 10., fg, 0.055)
            }
            if !g.icon(item, 28., y + 12.) {
                let (glyph, c) = match item.kind {
                    DIR => ("\u{e8b7}", if self.dark { 0xffca76 } else { 0xa45a09 }),
                    APP | EXE => ("\u{e71d}", accent),
                    DOC if item.title.to_ascii_lowercase().ends_with(".pdf") => {
                        ("\u{ea90}", if self.dark { 0xff998f } else { 0xbb3933 })
                    }
                    DOC => ("\u{e8a5}", if self.dark { 0x8ebaff } else { 0x245ab1 }),
                    _ => ("\u{e7c3}", sub),
                };
                let boxr = rect(27., y + 11., 34., 34.);
                g.fill(boxr, 8., c, 0.12);
                g.text(glyph, boxr, 19, 2, c)
            }
            let app = item.kind == APP;
            g.text(
                &item.title,
                rect(
                    76.,
                    y + if app { 0. } else { 4. },
                    485.,
                    if app { 56. } else { 26. },
                ),
                16,
                1,
                fg,
            );
            if !app {
                g.text(item.parent(), rect(76., y + 28., 490., 21.), 12, 0, sub)
            }
            let label = item.label();
            let tw = g.measure(label, 12, 0);
            g.text(label, rect(W - 46. - tw, y, tw + 3., 56.), 12, 0, sub);
            if i == self.row {
                g.text("\u{e751}", rect(W - 44., y, 26., 56.), 14, 2, accent)
            }
        }
        let bottom = h - 43.;
        g.fill(rect(20., bottom, W - 40., 1.), 0., fg, 0.11);
        let info = if !self.note.is_empty() {
            &self.note
        } else if self.status.contains('…') {
            &self.status
        } else {
            "Lumen"
        };
        g.text(info, rect(24., bottom, 285., 42.), 12, 1, sub);
        g.text(
            "↑ ↓  Navigate       Ctrl Enter  Show in folder       Enter  Open",
            rect(340., bottom, 340., 42.),
            12,
            0,
            sub,
        );
    }
}

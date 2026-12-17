use super::Settings;
use commkit_term::{Action, Attribute, Color, Erase, Mode, TerminalWrite};
use serde_json::{Value, json};
use std::collections::VecDeque;
use unicode_width::UnicodeWidthChar;

#[derive(Default, Clone, Copy, PartialEq)]
struct Style {
    fg: Color,
    bg: Color,
    flags: u8,
}

impl Style {
    fn apply(&mut self, a: Attribute) {
        use Attribute::*;
        let (mask, on) = match a {
            Reset => {
                *self = Self::default();
                return;
            }
            Foreground(c) => {
                self.fg = c;
                return;
            }
            Background(c) => {
                self.bg = c;
                return;
            }
            Bold => (1, true),
            Dim => (2, true),
            NormalIntensity => (3, false),
            Italic(on) => (4, on),
            Underline(on) => (8, on),
            Blink(on) => (16, on),
            Inverse(on) => (32, on),
            Hidden(on) => (64, on),
            Strike(on) => (128, on),
        };
        if on {
            self.flags |= mask
        } else {
            self.flags &= !mask
        }
    }
    fn color(c: Color) -> Value {
        match c {
            Color::Default => Value::Null,
            Color::Indexed(n) => json!(n),
            Color::Rgb(r, g, b) => json!(format!("#{r:02x}{g:02x}{b:02x}")),
        }
    }
}
#[derive(Default, Clone)]
struct Cell {
    ch: char,
    marks: Option<Box<str>>,
    style: Style,
    tail: bool,
}
// Clear a glyph only if the edit boundary splits its two display cells.
fn split_glyph(line: &mut [Cell], at: usize, blank: &Cell) {
    if at > 0 && line.get(at).is_some_and(|c| c.tail) {
        line[at - 1..=at].fill(blank.clone());
    }
}

impl Cell {
    fn append(&self, out: &mut String) {
        if self.tail {
            return;
        }
        out.push(if self.ch == '\0' { ' ' } else { self.ch });
        if let Some(marks) = &self.marks {
            out.push_str(marks)
        }
    }
}
type Line = Vec<Cell>;
#[derive(Default, Clone, Copy)]
struct Cursor {
    x: usize,
    y: usize,
    style: Style,
    drawing: bool,
}
struct Grid {
    lines: Vec<Line>,
    cursor: Cursor,
    saved: Cursor,
    top: usize,
    bottom: usize,
    pending_wrap: bool,
}
impl Grid {
    fn new(s: Settings) -> Self {
        Self {
            lines: vec![vec![Cell::default(); s.cols]; s.rows],
            cursor: Cursor::default(),
            saved: Cursor::default(),
            top: 0,
            bottom: s.rows - 1,
            pending_wrap: false,
        }
    }
}
pub struct Screen {
    options: Settings,
    grid: Grid,
    primary: Option<Grid>,
    history: VecDeque<Line>,
    wrap: bool,
    visible: bool,
    insert: bool,
    origin: bool,
    newline: bool,
    pub application_cursor: bool,
    pub bracketed_paste: bool,
}

impl Screen {
    pub fn new(options: Settings) -> Self {
        Self {
            options,
            grid: Grid::new(options),
            primary: None,
            history: VecDeque::new(),
            wrap: true,
            visible: true,
            insert: false,
            origin: false,
            newline: false,
            application_cursor: false,
            bracketed_paste: false,
        }
    }
    fn scroll(&mut self, top: usize, n: usize, up: bool, save: bool) {
        let g = &mut self.grid;
        let count = n.min(g.bottom + 1 - top);
        let area = &mut g.lines[top..=g.bottom];
        let blank = Cell {
            style: g.cursor.style,
            ..Default::default()
        };
        if up {
            area.rotate_left(count);
            let start = area.len() - count;
            for line in &mut area[start..] {
                if save
                    && self.primary.is_none()
                    && top == 0
                    && g.bottom + 1 == self.options.rows
                    && self.options.scrollback > 0
                {
                    let mut next = if self.history.len() == self.options.scrollback {
                        self.history.pop_front().unwrap()
                    } else {
                        vec![Cell::default(); self.options.cols]
                    };
                    next.fill(blank.clone());
                    self.history.push_back(std::mem::replace(line, next));
                } else {
                    line.fill(blank.clone());
                }
            }
        } else {
            area.rotate_right(count);
            for line in &mut area[..count] {
                line.fill(blank.clone());
            }
        }
    }
    fn index(&mut self, reverse: bool) {
        let g = &mut self.grid;
        g.pending_wrap = false;
        if g.cursor.y == if reverse { g.top } else { g.bottom } {
            let top = g.top;
            self.scroll(top, 1, !reverse, true);
        } else if reverse {
            g.cursor.y = g.cursor.y.saturating_sub(1)
        } else {
            g.cursor.y = (g.cursor.y + 1).min(self.options.rows - 1)
        }
    }
    fn put(&mut self, mut c: char) {
        let cols = self.options.cols;
        let g = &mut self.grid;
        if g.cursor.drawing && ('_'..='~').contains(&c) {
            c = " ◆▒␉␌␍␊°±␤␋┘┐┌└┼⎺⎻─⎼⎽├┤┴┬│≤≥π≠£·"
                .chars()
                .nth(c as usize - 95)
                .unwrap_or(c);
        }
        let Some(width) = c.width() else { return };
        if width == 0 {
            if !g.pending_wrap && g.cursor.x == 0 {
                return;
            }
            let line = &mut g.lines[g.cursor.y];
            let mut x = g.cursor.x - usize::from(!g.pending_wrap);
            if line[x].tail {
                x = x.saturating_sub(1)
            }
            let marks = line[x].marks.as_deref().unwrap_or("");
            if marks.len() < 32 {
                line[x].marks = Some(format!("{marks}{c}").into_boxed_str());
            }
            return;
        }
        if self.wrap && (g.pending_wrap || g.cursor.x + width > cols) {
            g.cursor.x = 0;
            self.index(false);
        }
        let g = &mut self.grid;
        let Cursor { x, y, style, .. } = g.cursor;
        if x + width > cols {
            return;
        }
        let line = &mut g.lines[y];
        split_glyph(line, x, &Cell::default());
        if self.insert {
            split_glyph(line, cols - width, &Cell::default());
            line[x..].rotate_right(width)
        } else {
            split_glyph(line, x + width, &Cell::default());
        }
        line[x] = Cell {
            ch: c,
            style,
            ..Default::default()
        };
        if width == 2 {
            line[x + 1] = Cell {
                tail: true,
                style,
                ..Default::default()
            };
        }
        g.cursor.x = (x + width).min(cols - 1);
        g.pending_wrap = x + width == cols && self.wrap;
    }
    fn set_mode(&mut self, mode: Mode, on: bool) {
        match mode {
            Mode::Wrap => self.wrap = on,
            Mode::CursorVisible => self.visible = on,
            Mode::Insert => self.insert = on,
            Mode::Newline => self.newline = on,
            Mode::ApplicationCursor => self.application_cursor = on,
            Mode::BracketedPaste => self.bracketed_paste = on,
            Mode::Origin => {
                self.origin = on;
                self.grid.cursor.x = 0;
                self.grid.cursor.y = if on { self.grid.top } else { 0 };
            }
            Mode::AlternateScreen => {
                if on && self.primary.is_none() {
                    self.primary = Some(std::mem::replace(&mut self.grid, Grid::new(self.options)));
                } else if !on && let Some(grid) = self.primary.take() {
                    self.grid = grid;
                }
            }
        }
    }
    pub fn apply(&mut self, a: Action, replies: &mut String, respond: bool) {
        use Action::*;
        let g = &mut self.grid;
        let Cursor { x, y, style, .. } = g.cursor;
        let blank = Cell {
            style,
            ..Default::default()
        };
        let cols = self.options.cols;
        let (first, last) = if self.origin {
            (g.top, g.bottom)
        } else {
            (0, self.options.rows - 1)
        };
        let pos = |v: u16| usize::from(v.saturating_sub(1));
        if !matches!(
            a,
            Print(_)
                | Style(_)
                | QueryCursor
                | QueryDevice
                | QueryStatus
                | Bell
                | LineDrawing(_)
                | SaveCursor
        ) {
            g.pending_wrap = false;
        }
        match a {
            Print(c) => self.put(c),
            Backspace => g.cursor.x = x.saturating_sub(1),
            CarriageReturn => g.cursor.x = 0,
            Tab => g.cursor.x = ((x / 8 + 1) * 8).min(cols - 1),
            LineFeed | NextLine => {
                if self.newline || a == NextLine {
                    g.cursor.x = 0;
                }
                self.index(false)
            }
            ReverseIndex => self.index(true),
            SaveCursor => g.saved = g.cursor,
            RestoreCursor => g.cursor = g.saved,
            Reset => *self = Self::new(self.options),
            Left(n) => g.cursor.x = x.saturating_sub(n as usize),
            Right(n) => g.cursor.x = (x + n as usize).min(cols - 1),
            Up(n) | Previous(n) => {
                g.cursor.y =
                    y.saturating_sub(n as usize)
                        .max(if y >= g.top { g.top } else { first });
                if matches!(a, Previous(_)) {
                    g.cursor.x = 0
                }
            }
            Down(n) | Next(n) => {
                g.cursor.y = (y + n as usize).min(if y <= g.bottom { g.bottom } else { last });
                if matches!(a, Next(_)) {
                    g.cursor.x = 0
                }
            }
            Column(n) => g.cursor.x = pos(n).min(cols - 1),
            Row(n) => g.cursor.y = (first + pos(n)).min(last),
            Position { row, column } => {
                g.cursor.y = (first + pos(row)).min(last);
                g.cursor.x = pos(column).min(cols - 1);
            }
            Margins { top, bottom } => {
                let bottom = if bottom == 0 {
                    self.options.rows - 1
                } else {
                    pos(bottom)
                };
                if pos(top) < bottom && bottom < self.options.rows {
                    g.top = pos(top);
                    g.bottom = bottom;
                    g.cursor.y = if self.origin { g.top } else { 0 };
                    g.cursor.x = 0;
                }
            }
            EraseLine(part) | EraseDisplay(part) => {
                if part == Erase::History {
                    self.history.clear();
                    return;
                }
                let display = matches!(a, EraseDisplay(_));
                let (start, end) = match part {
                    Erase::Before => (0, x + 1),
                    Erase::After => (x, cols),
                    _ => (0, cols),
                };
                split_glyph(&mut g.lines[y], start, &blank);
                split_glyph(&mut g.lines[y], end, &blank);
                g.lines[y][start..end].fill(blank.clone());
                if display && part != Erase::After {
                    for row in &mut g.lines[..y] {
                        row.fill(blank.clone());
                    }
                }
                if display && part != Erase::Before {
                    for row in &mut g.lines[y + 1..] {
                        row.fill(blank.clone());
                    }
                }
            }
            InsertChars(n) | DeleteChars(n) | EraseChars(n) => {
                let n = (n as usize).min(cols - x);
                if n == 0 {
                    return;
                }
                split_glyph(&mut g.lines[y], x, &blank);
                let edge = if matches!(a, InsertChars(_)) {
                    cols - n
                } else {
                    x + n
                };
                split_glyph(&mut g.lines[y], edge, &blank);
                let line = &mut g.lines[y][x..];
                if matches!(a, DeleteChars(_)) {
                    line.rotate_left(n);
                    let i = line.len() - n;
                    line[i..].fill(blank);
                } else {
                    if matches!(a, InsertChars(_)) {
                        line.rotate_right(n)
                    }
                    line[..n].fill(blank);
                }
            }
            InsertLines(n) | DeleteLines(n) => {
                if (g.top..=g.bottom).contains(&y) {
                    g.cursor.x = 0;
                    self.scroll(y, n as usize, matches!(a, DeleteLines(_)), false);
                }
            }
            ScrollUp(n) | ScrollDown(n) => {
                let top = g.top;
                self.scroll(top, n as usize, matches!(a, ScrollUp(_)), true);
            }
            SetMode(mode, on) => self.set_mode(mode, on),
            Style(attr) => g.cursor.style.apply(attr),
            LineDrawing(on) => g.cursor.drawing = on,
            QueryCursor | QueryStatus | QueryDevice if respond && replies.len() < 4000 => {
                let _ = replies.action(match a {
                    QueryCursor => CursorReport {
                        row: (y.saturating_sub(first) + 1) as u16,
                        column: (x + 1) as u16,
                    },
                    QueryStatus => StatusOk,
                    _ => DeviceReport,
                });
            }
            _ => {}
        }
    }

    pub fn snapshot(&self, offset: usize, styled: bool) -> Value {
        let g = &self.grid;
        let history = if self.primary.is_none() {
            self.history.len()
        } else {
            0
        };
        let offset = offset.min(history);
        let mut text = String::new();
        let mut rows = vec![];
        for i in 0..self.options.rows {
            let index = history - offset + i;
            let line = if index < history {
                &self.history[index]
            } else {
                &g.lines[index - history]
            };
            if i > 0 {
                text.push('\n')
            }
            // Preserve typed spaces (including shell prompts), omit untouched cells.
            if let Some(last) = line.iter().rposition(|c| c.ch != '\0') {
                for cell in &line[..=last] {
                    cell.append(&mut text);
                }
            }
            if !styled {
                continue;
            }
            let mut runs = vec![];
            let mut col = 0;
            while col < line.len() {
                let style = line[col].style;
                let start = col;
                let mut chars = String::new();
                while col < line.len() && line[col].style == style {
                    line[col].append(&mut chars);
                    col += 1;
                }
                runs.push(json!([
                    chars,
                    Style::color(style.fg),
                    Style::color(style.bg),
                    style.flags,
                    col - start
                ]));
            }
            rows.push(Value::Array(runs))
        }
        let mut out = json!({"text":text,"cols":self.options.cols,"rows":self.options.rows,
            "cursor":{"row":g.cursor.y+1,"column":g.cursor.x+1,"visible":self.visible},
            "scrollback":history,"offset":offset,"alternate":self.primary.is_some(),
            "application_cursor":self.application_cursor,"bracketed_paste":self.bracketed_paste});
        if styled {
            out["lines"] = Value::Array(rows)
        }
        out
    }
}

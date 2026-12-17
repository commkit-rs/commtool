mod screen;

use crate::{Result, config::Layer, trace::Trace};
use commkit_term::{Action, Key, Parser};
use screen::Screen;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Enter {
    Cr,
    Lf,
    Crlf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub cols: usize,
    pub rows: usize,
    pub scrollback: usize,
    pub local_echo: bool,
    pub replies: bool,
    pub line_mode: bool,
    pub enter: Enter,
    pub backspace_del: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            cols: 80,
            rows: 24,
            scrollback: 1000,
            local_echo: false,
            replies: false,
            line_mode: false,
            enter: Enter::Crlf,
            backspace_del: true,
        }
    }
}
impl Settings {
    pub fn validate(self) -> Result<()> {
        if !(2..=240).contains(&self.cols)
            || !(2..=100).contains(&self.rows)
            || self.scrollback > 10000
        {
            return Err("Choose 2–240 columns, 2–100 rows and 0–10000 lines of scrollback".into());
        }
        Ok(())
    }
    fn newline(self) -> &'static str {
        match self.enter {
            Enter::Cr => "\r",
            Enter::Lf => "\n",
            Enter::Crlf => "\r\n",
        }
    }
}

pub struct Terminal {
    id: String,
    options: Settings,
    passive: bool,
    parser: Parser,
    echo: Parser,
    screen: Screen,
    version: u64,
}

impl Terminal {
    // A terminal observes UART traffic independently of the COBS channel.
    // Changing input settings preserves the current screen and stream position.
    pub fn attach(previous: Option<Self>, layer: &Layer, trace: &Trace) -> Self {
        let options = layer.terminal.unwrap_or_default();
        if let Some(mut old) = previous
            && old.id == layer.id
            && old.options.cols == options.cols
            && old.options.rows == options.rows
            && old.options.scrollback == options.scrollback
        {
            old.passive = layer.passive;
            old.options = options;
            return old;
        }
        let mut term = Self {
            id: layer.id.clone(),
            options,
            passive: layer.passive,
            parser: Parser::new(),
            echo: Parser::new(),
            screen: Screen::new(options),
            version: 0,
        };
        // Captured UART chunks can exceed the editable message size.
        let mut data = Vec::new();
        for row in trace.capture.iter().filter(|r| {
            r.id == layer.parent && (r.dir == "RX" || options.local_echo && r.dir == "TX")
        }) {
            data.clear();
            data.extend(
                row.data
                    .split_ascii_whitespace()
                    .filter_map(|s| u8::from_str_radix(s, 16).ok()),
            );
            term.feed(&data, row.dir == "TX", false);
        }
        term
    }
    pub fn reset_stream(&mut self) {
        self.parser.reset();
        self.echo.reset();
    }
    pub fn clear(&mut self) {
        self.reset_stream();
        self.screen = Screen::new(self.options);
        self.version += 1;
    }
    pub fn feed(&mut self, data: &[u8], tx: bool, live: bool) -> Vec<u8> {
        if tx && !self.options.local_echo {
            return vec![];
        }
        let mut replies = String::new();
        let respond = live && !tx && !self.passive && self.options.replies;
        let parser = if tx { &mut self.echo } else { &mut self.parser };
        parser.feed(data, &mut |a| {
            // Local echo must not execute outgoing key sequences as display commands.
            if !tx
                || matches!(
                    a,
                    Action::Print(_)
                        | Action::CarriageReturn
                        | Action::LineFeed
                        | Action::Backspace
                        | Action::Tab
                )
            {
                self.screen.apply(a, &mut replies, respond);
            }
        });
        self.version += 1;
        replies.into_bytes()
    }
    pub fn read(&self, args: &Value) -> Value {
        if args["after"].as_u64() == Some(self.version) {
            return json!({"unchanged":true});
        }
        let mut value = self.screen.snapshot(
            args["offset"].as_u64().unwrap_or(0) as usize,
            args["styled"] == true,
        );
        value["version"] = json!(self.version);
        value
    }
    pub fn input(&self, args: &Value) -> Result<Vec<u8>> {
        let data = if let Some(key) = args["key"].as_str() {
            if let Some(control) = key.strip_prefix("Ctrl+") {
                match control.as_bytes() {
                    [c] if (b'@'..=b'_').contains(&c.to_ascii_uppercase()) => vec![c & 31],
                    _ => return Err("Invalid control key".into()),
                }
            } else {
                self.key(key)?.as_bytes().to_vec()
            }
        } else {
            let text = args["text"].as_str().ok_or("Missing terminal input")?;
            let mut data = if args["paste"] == true && self.screen.bracketed_paste {
                let start = Key::PasteStart.sequence(false).unwrap();
                let end = Key::PasteEnd.sequence(false).unwrap();
                format!("{start}{text}{end}")
            } else {
                text.to_owned()
            };
            if args["enter"] == true {
                data.push_str(self.options.newline());
            }
            data.into_bytes()
        };
        if data.is_empty() || data.len() > 4095 {
            return Err("Send 1–4095 UART bytes at a time".into());
        }
        Ok(data)
    }
    fn key(&self, name: &str) -> Result<&'static str> {
        use Key::*;
        let key = match name {
            "Enter" => return Ok(self.options.newline()),
            "Escape" => return Ok("\x1b"),
            "Tab" => return Ok("\t"),
            "Backspace" => {
                return Ok(if self.options.backspace_del {
                    "\x7f"
                } else {
                    "\x08"
                });
            }
            "ArrowUp" => Up,
            "ArrowDown" => Down,
            "ArrowLeft" => Left,
            "ArrowRight" => Right,
            "Home" => Home,
            "End" => End,
            "PageUp" => PageUp,
            "PageDown" => PageDown,
            "Insert" => Insert,
            "Delete" => Delete,
            _ if name.starts_with('F') => Function(name[1..].parse().unwrap_or(0)),
            _ => return Err(format!("Unknown terminal key {name}")),
        };
        key.sequence(self.screen.application_cursor)
            .ok_or_else(|| "Expected F1–F12".into())
    }
}

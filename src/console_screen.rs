//! Turns the escape-coded output of a Windows pseudo console back into lines.
//!
//! A pseudo console sends screen updates, not the program's own bytes: it moves
//! the cursor, repaints cells and echoes whatever is typed into it.

use std::collections::VecDeque;

pub const WIDTH: usize = 400;
pub const HEIGHT: usize = 1000;

const PROMPT: &str = "Steam>";

#[derive(Debug, PartialEq, Eq)]
pub enum ScreenEvent {
    Line(String),
    Tail(String),
    Prompt,
    /// Bytes the console host expects back on its input.
    Reply(&'static str),
}

#[derive(Default, Clone)]
struct Row {
    cells: Vec<char>,
    /// Cells before this index belong to a prompt that was already reported.
    start: usize,
    prompted: bool,
    tail: String,
    line: Option<String>,
}

impl Row {
    fn text(&self) -> String {
        let text: String = self.cells.iter().skip(self.start).collect();
        text.trim().to_string()
    }
}

enum State {
    Ground,
    Escape,
    EscapeSkip,
    Csi(String),
    Osc { escape: bool },
}

pub struct Screen {
    rows: VecDeque<Row>,
    row: usize,
    col: usize,
    state: State,
    /// Text that was typed and has not been seen as an echo yet.
    typed: VecDeque<String>,
    secrets: Vec<String>,
    events: Vec<ScreenEvent>,
}

impl Screen {
    pub fn new() -> Self {
        Self {
            rows: VecDeque::from(vec![Row::default()]),
            row: 0,
            col: 0,
            state: State::Ground,
            typed: VecDeque::new(),
            secrets: Vec::new(),
            events: Vec::new(),
        }
    }

    pub fn typed(&mut self, text: &str, secret: bool) {
        self.typed.push_back(text.to_string());
        if secret && !text.is_empty() {
            self.secrets.push(text.to_string());
        }
    }

    pub fn feed(&mut self, text: &str) -> Vec<ScreenEvent> {
        for ch in text.chars() {
            self.advance(ch);
        }
        self.report_current();
        std::mem::take(&mut self.events)
    }

    pub fn finish(&mut self) -> Vec<ScreenEvent> {
        self.report_current();
        self.complete(self.row);
        std::mem::take(&mut self.events)
    }

    fn advance(&mut self, ch: char) {
        match std::mem::replace(&mut self.state, State::Ground) {
            State::Ground => match ch {
                '\x1b' => self.state = State::Escape,
                '\r' => self.col = 0,
                '\n' => self.move_to(self.row + 1, self.col),
                '\x08' => self.col = self.col.saturating_sub(1),
                '\t' => self.col = (self.col / 8 + 1) * 8,
                ch if ch.is_control() => {}
                ch => self.put(ch),
            },
            State::Escape => match ch {
                '[' => self.state = State::Csi(String::new()),
                ']' | 'P' | '_' | '^' => self.state = State::Osc { escape: false },
                '(' | ')' | '#' | ' ' => self.state = State::EscapeSkip,
                _ => {}
            },
            State::EscapeSkip => {}
            State::Csi(mut params) => {
                if ('\x40'..='\x7e').contains(&ch) {
                    self.csi(&params, ch);
                } else {
                    if params.len() < 64 {
                        params.push(ch);
                    }
                    self.state = State::Csi(params);
                }
            }
            State::Osc { escape } => {
                if ch != '\x07' && !(escape && ch == '\\') {
                    self.state = State::Osc {
                        escape: ch == '\x1b',
                    };
                }
            }
        }
    }

    fn csi(&mut self, params: &str, action: char) {
        let private = params.starts_with(['?', '>', '=', '<']);
        let number = |index: usize| {
            params
                .split(';')
                .nth(index)
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(0)
        };
        let count = number(0).clamp(1, WIDTH.max(HEIGHT));
        match action {
            _ if private => {}
            'H' | 'f' => self.move_to(number(0).max(1) - 1, number(1).max(1) - 1),
            'd' => self.move_to(count - 1, self.col),
            'G' => self.col = count - 1,
            'A' => self.move_to(self.row.saturating_sub(count), self.col),
            'B' => self.move_to(self.row + count, self.col),
            'C' => self.col += count,
            'D' => self.col = self.col.saturating_sub(count),
            'E' => self.move_to(self.row + count, 0),
            'J' => self.erase_display(number(0)),
            'K' => self.erase_line(number(0)),
            'X' => {
                let col = self.col;
                let cells = &mut self.rows[self.row].cells;
                let end = (col + count).min(cells.len());
                for cell in cells.iter_mut().take(end).skip(col) {
                    *cell = ' ';
                }
            }
            'P' => {
                let col = self.col;
                let cells = &mut self.rows[self.row].cells;
                if col < cells.len() {
                    cells.drain(col..(col + count).min(cells.len()));
                }
            }
            // The console host waits for these answers before it starts the program.
            'n' if number(0) == 6 => self.events.push(ScreenEvent::Reply("\x1b[1;1R")),
            'c' => self.events.push(ScreenEvent::Reply("\x1b[?61c")),
            _ => {}
        }
    }

    fn put(&mut self, ch: char) {
        if self.col >= WIDTH {
            self.move_to(self.row + 1, 0);
        }
        let cells = &mut self.rows[self.row].cells;
        if cells.len() <= self.col {
            cells.resize(self.col + 1, ' ');
        }
        cells[self.col] = ch;
        self.col += 1;
    }

    fn move_to(&mut self, row: usize, col: usize) {
        for finished in self.row..row.min(self.rows.len()) {
            self.complete(finished);
        }
        self.row = row;
        self.col = col.min(WIDTH);
        while self.rows.len() <= self.row {
            self.rows.push_back(Row::default());
            if self.rows.len() > HEIGHT {
                self.rows.pop_front();
                self.row -= 1;
            }
        }
    }

    fn erase_line(&mut self, mode: usize) {
        let col = self.col;
        let cells = &mut self.rows[self.row].cells;
        match mode {
            0 => cells.truncate(col),
            1 => cells.iter_mut().take(col + 1).for_each(|cell| *cell = ' '),
            _ => cells.clear(),
        }
    }

    fn erase_display(&mut self, mode: usize) {
        let (from, to) = match mode {
            0 => (self.row + 1, self.rows.len()),
            1 => (0, self.row),
            _ => (0, self.rows.len()),
        };
        if mode < 2 {
            self.erase_line(mode);
        }
        for row in self.rows.range_mut(from..to) {
            row.cells.clear();
        }
    }

    /// Remove the echo of typed text, which may be masked or only half painted.
    fn without_echo(&self, row: &Row) -> (String, bool) {
        let text = row.text();
        let asked = row.prompted || !row.tail.is_empty();
        let Some(typed) = self.typed.front().filter(|_| asked) else {
            return (text, false);
        };
        let rest = text.strip_prefix(row.tail.as_str()).unwrap_or(&text).trim();
        let masked = !rest.is_empty() && rest.chars().all(|ch| ch == '*');
        if text.starts_with(&row.tail) && (rest.is_empty() || masked || typed.starts_with(rest)) {
            return (row.tail.clone(), true);
        }
        (text, false)
    }

    fn redact(&self, mut text: String) -> String {
        for secret in &self.secrets {
            text = text.replace(secret.as_str(), "********");
        }
        text
    }

    fn report_current(&mut self) {
        let row = &self.rows[self.row];
        let (text, _) = self.without_echo(row);
        if let Some(index) = text.rfind(PROMPT) {
            let before = self.redact(text[..index].trim().to_string());
            if !before.is_empty() {
                self.events.push(ScreenEvent::Line(before));
            }
            self.events.push(ScreenEvent::Prompt);
            let row = &mut self.rows[self.row];
            let prompt: Vec<char> = PROMPT.chars().collect();
            let end = row
                .cells
                .windows(prompt.len())
                .rposition(|cells| cells == prompt)
                .map_or(row.cells.len(), |index| index + prompt.len());
            row.start = end;
            row.prompted = true;
            row.tail.clear();
        } else if !text.is_empty() && text != row.tail && row.line.as_ref() != Some(&text) {
            let shown = self.redact(text.clone());
            self.events.push(ScreenEvent::Tail(shown));
            self.rows[self.row].tail = text;
        }
    }

    fn complete(&mut self, index: usize) {
        let row = &self.rows[index];
        let text = row.text();
        if row.line.as_ref() == Some(&text) {
            return;
        }
        if text.contains(PROMPT) {
            let current = std::mem::replace(&mut self.row, index);
            self.report_current();
            self.row = current;
            return self.complete(index);
        }
        let (shown, echoed) = self.without_echo(row);
        self.rows[index].line = Some(text);
        if echoed {
            self.typed.pop_front();
        } else if !shown.is_empty() {
            let shown = self.redact(shown);
            self.events.push(ScreenEvent::Line(shown));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> ScreenEvent {
        ScreenEvent::Line(text.to_string())
    }

    fn tail(text: &str) -> ScreenEvent {
        ScreenEvent::Tail(text.to_string())
    }

    #[test]
    fn answers_the_cursor_query_and_skips_the_title() {
        let mut screen = Screen::new();
        let events = screen.feed("\x1b[6n\x1b[2J\x1b[m\x1b[H\x1b]0;C:\\steamcmd.exe\x07\x1b[?25h");
        assert_eq!(events, vec![ScreenEvent::Reply("\x1b[1;1R")]);
    }

    #[test]
    fn cursor_moves_split_lines() {
        let mut screen = Screen::new();
        let events = screen.feed("Loading Steam API...OK\x1b[3;1HLogged\x1b[1Cin OK\r\n");
        assert_eq!(
            events,
            vec![line("Loading Steam API...OK"), line("Logged in OK")]
        );
    }

    #[test]
    fn repainted_cells_update_the_progress_line() {
        let mut screen = Screen::new();
        assert_eq!(
            screen.feed("[ 10%] Downloading"),
            vec![tail("[ 10%] Downloading")]
        );
        assert_eq!(
            screen.feed("\x1b[1;3H25\x1b[1;19H"),
            vec![tail("[ 25%] Downloading")]
        );
        assert_eq!(screen.finish(), vec![line("[ 25%] Downloading")]);
    }

    #[test]
    fn repainting_a_finished_row_reports_nothing_new() {
        let mut screen = Screen::new();
        screen.feed("first\r\nsecond\r\nSteam>");
        assert!(screen.feed("\x1b[Hfirst\r\nsecond\r\nSteam>").is_empty());
    }

    #[test]
    fn command_echo_is_not_a_second_prompt() {
        let mut screen = Screen::new();
        assert_eq!(screen.feed("\r\nSteam>"), vec![ScreenEvent::Prompt]);
        screen.typed("workshop_download_item 620 1", false);
        assert!(screen.feed("workshop_down").is_empty());
        assert!(screen.feed("load_item 620 1").is_empty());
        assert_eq!(
            screen.feed("\r\nDownloading item 1 ...\r\nSteam>"),
            vec![line("Downloading item 1 ..."), ScreenEvent::Prompt]
        );
    }

    #[test]
    fn output_after_a_prompt_without_echo_is_kept() {
        let mut screen = Screen::new();
        screen.feed("Steam>");
        screen.typed("workshop_download_item 620 1", false);
        assert_eq!(
            screen.feed("Downloading item 1 ...\r\n"),
            vec![line("Downloading item 1 ...")]
        );
    }

    #[test]
    fn guard_code_is_asked_once_and_never_shown() {
        let mut screen = Screen::new();
        assert_eq!(
            screen.feed("Steam Guard code:"),
            vec![tail("Steam Guard code:")]
        );
        screen.typed("AB1CD", true);
        assert!(screen.feed("AB").is_empty());
        assert!(screen.feed("1CD").is_empty());
        assert_eq!(
            screen.feed("\r\nWaiting for user info...OK\r\n"),
            vec![line("Waiting for user info...OK")]
        );
    }

    #[test]
    fn masked_or_hidden_password_is_accepted() {
        for echo in ["", "********", "hunter22"] {
            let mut screen = Screen::new();
            assert_eq!(screen.feed("password: "), vec![tail("password:")]);
            screen.typed("hunter22", true);
            assert_eq!(
                screen.feed(&format!("{echo}\r\nLogging in user\r\n")),
                vec![line("Logging in user")]
            );
        }
    }

    #[test]
    fn secrets_are_redacted_anywhere() {
        let mut screen = Screen::new();
        screen.typed("hunter22", true);
        assert_eq!(
            screen.feed("odd hunter22 output\r\n"),
            vec![line("odd ******** output")]
        );
    }

    #[test]
    fn long_sessions_scroll() {
        let mut screen = Screen::new();
        for index in 0..HEIGHT + 20 {
            assert_eq!(
                screen.feed(&format!("line {index}\r\n")),
                vec![line(&format!("line {index}"))]
            );
        }
        assert_eq!(screen.feed("Steam>"), vec![ScreenEvent::Prompt]);
    }
}

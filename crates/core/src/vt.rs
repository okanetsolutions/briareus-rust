//! Port of core/vt.c: a terminal emulator's state, without a window: the xterm subset that ConPTY and the programs
//! behind ssh write (cursor moves, erases, scroll regions, SGR colours, the alternate screen, DEC line drawing, OSC
//! titles), into a grid of cells with a scrollback above it. The app's terminal window paints the grid and feeds it what
//! the pseudoconsole prints.
//!
//! The state machine is a VT500-style parser (ground, escape, CSI, OSC and the strings it skips) over a grid of cells,
//! with the main and alternate screens and a ring of scrollback lines.

use std::collections::VecDeque;

/// A colour is the terminal's default, one of the 256 indexed colours, or 24-bit RGB (0xRRGGBB in the low bits).
pub const VT_COLOR_DEFAULT: u32 = 0;
pub const VT_COLOR_INDEX: u32 = 0x0100_0000;
pub const VT_COLOR_RGB: u32 = 0x0200_0000;

/// `VT_COLOR_KIND`: which of the three a colour is.
pub const fn vt_color_kind(c: u32) -> u32 {
    c & 0xFF00_0000
}

pub const VT_BOLD: u16 = 1;
pub const VT_DIM: u16 = 2;
pub const VT_ITALIC: u16 = 4;
pub const VT_UNDERLINE: u16 = 8;
pub const VT_INVERSE: u16 = 16;
pub const VT_HIDDEN: u16 = 32;
pub const VT_STRIKE: u16 = 64;
/// The first half of a double-width character.
pub const VT_WIDE: u16 = 128;
/// The cell a double-width character's second half covers; never painted on its own.
pub const VT_WIDE_TAIL: u16 = 256;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VtCell {
    pub ch: u32,
    pub fg: u32,
    pub bg: u32,
    pub attr: u16,
}

const MAX_PARAMS: usize = 16;
const OSC_MAX: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ground,
    Esc,
    EscInter,
    Csi,
    Osc,
    OscEsc,
    Str,
    StrEsc,
    Charset,
}

#[derive(Clone, Copy, Debug, Default)]
struct Saved {
    x: i32,
    y: i32,
    pen: VtCell,
    origin: bool,
    autowrap: bool,
    g0_lines: bool,
    g1_lines: bool,
    shift_out: bool,
}

/// A terminal: the screens, the scrollback, the modes and the parser.
#[derive(Clone, Debug)]
pub struct Vt {
    cols: i32,
    rows: i32,
    main: Vec<VtCell>,
    alt: Vec<VtCell>,
    /// The screen in use is `alt` rather than `main`.
    on_alt: bool,
    /// Oldest first; each line keeps the width it was written at, trailing blanks dropped.
    sb: VecDeque<Vec<VtCell>>,
    sb_cap: usize,
    /// Lines that ever left the top of the main screen.
    pushed: u64,
    x: i32,
    y: i32,
    wrap_pending: bool,
    /// The attributes new characters and erases take.
    pen: VtCell,
    /// The scroll region, inclusive.
    top: i32,
    bottom: i32,
    tabs: Vec<bool>,
    cursor_visible: bool,
    autowrap: bool,
    origin: bool,
    insert: bool,
    app_cursor: bool,
    app_keypad: bool,
    bracketed: bool,
    newline_mode: bool,
    /// What ConPTY asks its terminal for: focus reports and Win32 input records.
    focus_events: bool,
    win32_input: bool,
    /// DEC special graphics in G0 / G1, and SO selecting G1.
    g0_lines: bool,
    g1_lines: bool,
    shift_out: bool,
    saved: Saved,
    saved_alt: Saved,
    // The parser.
    state: State,
    /// -1 for a parameter left empty.
    params: [i32; MAX_PARAMS],
    nparams: usize,
    private_mark: u8,
    inter: u8,
    charset_target: i32,
    osc: Vec<u8>,
    utf8_cp: u32,
    utf8_need: i32,
    /// For REP.
    last_char: u32,
    response: Vec<u8>,
    title: Option<String>,
    title_changed: bool,
    bell: bool,
}

fn clampi(v: i32, lo: i32, hi: i32) -> i32 {
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

/// DEC special graphics: the line-drawing set `ESC ( 0` selects, for 0x60...0x7E.
fn dec_graphic(c: u32) -> u32 {
    const MAP: [u16; 31] = [
        0x25C6, 0x2592, 0x2409, 0x240C, 0x240D, 0x240A, 0x00B0, 0x00B1, 0x2424, 0x240B, 0x2518, 0x2510, 0x250C, 0x2514,
        0x253C, 0x23BA, 0x23BB, 0x2500, 0x23BC, 0x23BD, 0x251C, 0x2524, 0x2534, 0x252C, 0x2502, 0x2264, 0x2265, 0x03C0,
        0x2260, 0x00A3, 0x00B7,
    ];
    if (0x60..=0x7E).contains(&c) { MAP[(c - 0x60) as usize] as u32 } else { c }
}

/// How many cells a code point takes: 0 for combining marks, 2 for East Asian wide characters and emoji, else 1.
pub fn vt_char_width(c: u32) -> i32 {
    // Combining marks and zero-width joiners ride on the cell before them.
    const ZERO_WIDTH: [(u32, u32); 8] = [
        (0, 0),
        (0x0300, 0x036F),
        (0x1AB0, 0x1AFF),
        (0x1DC0, 0x1DFF),
        (0x20D0, 0x20FF),
        (0xFE20, 0xFE2F),
        (0x200B, 0x200D),
        (0xFE0E, 0xFE0F),
    ];
    const WIDE: [(u32, u32); 15] = [
        (0x1100, 0x115F),
        (0x2E80, 0x303E),
        (0x3041, 0x33FF),
        (0x3400, 0x4DBF),
        (0x4E00, 0x9FFF),
        (0xA000, 0xA4CF),
        (0xAC00, 0xD7A3),
        (0xF900, 0xFAFF),
        (0xFE30, 0xFE4F),
        (0xFF00, 0xFF60),
        (0xFFE0, 0xFFE6),
        (0x1F300, 0x1F64F),
        (0x1F900, 0x1F9FF),
        (0x1F680, 0x1F6FF),
        (0x20000, 0x3FFFD),
    ];
    let within = |ranges: &[(u32, u32)]| ranges.iter().any(|&(a, b)| (a..=b).contains(&c));
    if within(&ZERO_WIDTH) {
        0
    } else if within(&WIDE) {
        2
    } else {
        1
    }
}

/// The 256-colour palette's RGB for an index from 16 up (the cube and the greys); the first 16 are the app's to choose.
pub fn vt_index_rgb(i: i32) -> u32 {
    if i < 16 {
        return 0;
    }
    if i < 232 {
        const STEPS: [u32; 6] = [0, 95, 135, 175, 215, 255];
        let i = (i - 16) as usize;
        return STEPS[i / 36] << 16 | STEPS[(i / 6) % 6] << 8 | STEPS[i % 6];
    }
    let g = (8 + (i - 232) * 10) as u32;
    g << 16 | g << 8 | g
}

fn push_utf8(s: &mut Vec<u8>, c: u32) {
    let ch = char::from_u32(c).unwrap_or('\u{fffd}');
    let mut buf = [0u8; 4];
    s.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
}

impl Vt {
    pub fn new(cols: i32, rows: i32, scrollback: usize) -> Vt {
        let (cols, rows) = (cols.max(1), rows.max(1));
        let cells = cols as usize * rows as usize;
        let mut vt = Vt {
            cols,
            rows,
            main: vec![VtCell::default(); cells],
            alt: vec![VtCell::default(); cells],
            on_alt: false,
            sb: VecDeque::new(),
            sb_cap: scrollback,
            pushed: 0,
            x: 0,
            y: 0,
            wrap_pending: false,
            pen: VtCell::default(),
            top: 0,
            bottom: 0,
            tabs: vec![false; cols as usize],
            cursor_visible: true,
            autowrap: true,
            origin: false,
            insert: false,
            app_cursor: false,
            app_keypad: false,
            bracketed: false,
            newline_mode: false,
            focus_events: false,
            win32_input: false,
            g0_lines: false,
            g1_lines: false,
            shift_out: false,
            saved: Saved::default(),
            saved_alt: Saved::default(),
            state: State::Ground,
            params: [0; MAX_PARAMS],
            nparams: 0,
            private_mark: 0,
            inter: 0,
            charset_target: 0,
            osc: Vec::new(),
            utf8_cp: 0,
            utf8_need: 0,
            last_char: 0,
            response: Vec::new(),
            title: None,
            title_changed: false,
            bell: false,
        };
        vt.reset_modes();
        vt.reset_tabs();
        let b = vt.blank();
        vt.main.fill(b);
        vt.alt.fill(b);
        vt.saved.pen = vt.pen;
        vt.saved.autowrap = true;
        vt.saved_alt = vt.saved;
        vt
    }

    // MARK: - Readers

    pub fn cols(&self) -> i32 {
        self.cols
    }
    pub fn rows(&self) -> i32 {
        self.rows
    }
    /// Lines held above the screen.
    pub fn scrollback(&self) -> i32 {
        self.sb.len() as i32
    }
    /// How many lines ever left the top of the main screen, so a view or a selection can follow its text as it
    /// scrolls.
    pub fn lines_pushed(&self) -> u64 {
        self.pushed
    }
    pub fn app_cursor(&self) -> bool {
        self.app_cursor
    }
    pub fn app_keypad(&self) -> bool {
        self.app_keypad
    }
    pub fn bracketed_paste(&self) -> bool {
        self.bracketed
    }
    pub fn alt_screen(&self) -> bool {
        self.on_alt
    }
    /// Whether the program asked for focus in/out reports (mode 1004). A program's reset (RIS, DECSTR) keeps it:
    /// ConPTY does not always ask again.
    pub fn focus_events(&self) -> bool {
        self.focus_events
    }
    /// Whether the program asked for keys as Win32 input records (mode 9001, which ConPTY asks of the terminal it
    /// writes to). A program's reset keeps it.
    pub fn win32_input(&self) -> bool {
        self.win32_input
    }
    /// What a typed ESC or CR goes to ConPTY as once it asks for Win32 input records: the Escape or Return key's press
    /// and release (`CSI Vk;Sc;Uc;Kd;Cs;Rc _`). ConPTY holds a bare ESC as the start of a sequence and drops it when the
    /// next sequence arrives. `None` when the character goes as itself.
    pub fn key_record(&self, ch: u32) -> Option<String> {
        if !self.win32_input || (ch != 0x1B && ch != u32::from(b'\r')) {
            return None;
        }
        // Both keys' virtual key codes are their characters; 1 and 28 are their scan codes.
        let (key, scan) = (ch, if ch == 0x1B { 1 } else { 28 });
        Some(format!("\x1b[{key};{scan};{key};1;0;1_\x1b[{key};{scan};{key};0;0;1_"))
    }
    /// The title an OSC 0 or 2 set; `None` when none was.
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }
    /// Whether the title changed since the last call; clears the flag.
    pub fn take_title_changed(&mut self) -> bool {
        std::mem::take(&mut self.title_changed)
    }
    /// Whether BEL rang since the last call; clears the flag.
    pub fn take_bell(&mut self) -> bool {
        std::mem::take(&mut self.bell)
    }
    /// The cursor's cell and whether it is shown.
    pub fn cursor(&self) -> (i32, i32, bool) {
        (self.x.min(self.cols - 1), self.y, self.cursor_visible)
    }
    /// A line: 0...rows-1 on screen, -1...-scrollback above it. Its length is how many cells it holds (a scrollback
    /// line keeps the width it was written at). `None` past either end.
    pub fn line(&self, y: i32) -> Option<&[VtCell]> {
        if y >= 0 {
            if y >= self.rows {
                return None;
            }
            let c = self.cols as usize;
            let start = y as usize * c;
            return Some(&self.grid()[start..start + c]);
        }
        let back = (-(y as i64)) as usize;
        if back > self.sb.len() {
            return None;
        }
        Some(&self.sb[self.sb.len() - back])
    }
    /// Bytes the terminal answers with (cursor position and device attribute reports), to write back to the program.
    /// `None` when there is nothing to send.
    pub fn take_response(&mut self) -> Option<Vec<u8>> {
        (!self.response.is_empty()).then(|| std::mem::take(&mut self.response))
    }
    /// Empties the scrollback, keeping the screen.
    pub fn clear_scrollback(&mut self) {
        self.sb.clear();
    }

    // MARK: - The grid

    fn blank(&self) -> VtCell {
        VtCell { ch: ' ' as u32, fg: VT_COLOR_DEFAULT, bg: self.pen.bg, attr: 0 }
    }
    fn grid(&self) -> &[VtCell] {
        if self.on_alt { &self.alt } else { &self.main }
    }
    fn grid_mut(&mut self) -> &mut [VtCell] {
        if self.on_alt { &mut self.alt } else { &mut self.main }
    }
    fn row(&mut self, y: i32) -> &mut [VtCell] {
        let c = self.cols as usize;
        let start = y as usize * c;
        &mut self.grid_mut()[start..start + c]
    }
    /// Cells `from..to` of the grid in use, as row-major indices.
    fn fill(&mut self, from: usize, to: usize, v: VtCell) {
        self.grid_mut()[from..to].fill(v);
    }

    fn reset_tabs(&mut self) {
        for (i, t) in self.tabs.iter_mut().enumerate() {
            *t = i > 0 && i % 8 == 0;
        }
    }
    fn reset_modes(&mut self) {
        self.pen = VtCell { ch: ' ' as u32, ..VtCell::default() };
        self.top = 0;
        self.bottom = self.rows - 1;
        self.cursor_visible = true;
        self.autowrap = true;
        self.origin = false;
        self.insert = false;
        self.app_cursor = false;
        self.app_keypad = false;
        self.bracketed = false;
        self.newline_mode = false;
        self.g0_lines = false;
        self.g1_lines = false;
        self.shift_out = false;
        self.wrap_pending = false;
    }

    // MARK: - Scrolling

    /// Keeps row `y` of the main screen in the scrollback, its trailing blanks dropped.
    fn push_scrollback(&mut self, y: usize) {
        self.pushed += 1;
        if self.sb_cap == 0 {
            return;
        }
        let c = self.cols as usize;
        let row = &self.main[y * c..(y + 1) * c];
        let mut width = c;
        while width > 0 {
            let cell = row[width - 1];
            if cell.ch != ' ' as u32 || cell.attr != 0 || vt_color_kind(cell.bg) != VT_COLOR_DEFAULT {
                break;
            }
            width -= 1;
        }
        let line = row[..width].to_vec();
        if self.sb.len() == self.sb_cap {
            self.sb.pop_front();
        }
        self.sb.push_back(line);
    }

    /// Moves the lines between `top` and `bottom` up by `n`, blanking the ones that come in at the bottom. Lines leaving
    /// the top of the main screen's full-height region are kept in the scrollback.
    fn scroll_up(&mut self, top: i32, bottom: i32, n: i32) {
        let height = bottom - top + 1;
        if n <= 0 || height <= 0 {
            return;
        }
        let n = n.min(height);
        if top == 0 && !self.on_alt {
            for i in 0..n {
                self.push_scrollback(i as usize);
            }
        }
        let c = self.cols as usize;
        let (top, bottom, n) = (top as usize, bottom as usize, n as usize);
        self.grid_mut().copy_within((top + n) * c..(bottom + 1) * c, top * c);
        let b = self.blank();
        self.fill((bottom + 1 - n) * c, (bottom + 1) * c, b);
    }
    fn scroll_down(&mut self, top: i32, bottom: i32, n: i32) {
        let height = bottom - top + 1;
        if n <= 0 || height <= 0 {
            return;
        }
        let n = n.min(height);
        let c = self.cols as usize;
        let (top, bottom, n) = (top as usize, bottom as usize, n as usize);
        self.grid_mut().copy_within(top * c..(bottom + 1 - n) * c, (top + n) * c);
        let b = self.blank();
        self.fill(top * c, (top + n) * c, b);
    }

    fn linefeed(&mut self) {
        self.wrap_pending = false;
        if self.y == self.bottom {
            self.scroll_up(self.top, self.bottom, 1);
        } else if self.y < self.rows - 1 {
            self.y += 1;
        }
    }
    fn reverse_index(&mut self) {
        self.wrap_pending = false;
        if self.y == self.top {
            self.scroll_down(self.top, self.bottom, 1);
        } else if self.y > 0 {
            self.y -= 1;
        }
    }

    // MARK: - Cursor

    fn move_to(&mut self, x: i32, y: i32) {
        self.wrap_pending = false;
        let (lo, hi) = if self.origin { (self.top, self.bottom) } else { (0, self.rows - 1) };
        self.x = clampi(x, 0, self.cols - 1);
        self.y = clampi(y, lo, hi);
    }
    /// Up or down without leaving the scroll region when the cursor starts inside it.
    fn move_rows(&mut self, dy: i32) {
        let y = self.y.saturating_add(dy);
        let (lo, hi) = if self.y >= self.top && self.y <= self.bottom { (self.top, self.bottom) } else { (0, self.rows - 1) };
        self.wrap_pending = false;
        self.y = clampi(y, lo, hi);
    }

    fn save_cursor(&mut self) {
        let s = Saved {
            x: self.x,
            y: self.y,
            pen: self.pen,
            origin: self.origin,
            autowrap: self.autowrap,
            g0_lines: self.g0_lines,
            g1_lines: self.g1_lines,
            shift_out: self.shift_out,
        };
        if self.on_alt {
            self.saved_alt = s;
        } else {
            self.saved = s;
        }
    }
    fn restore_cursor(&mut self) {
        let s = if self.on_alt { self.saved_alt } else { self.saved };
        self.pen = s.pen;
        self.origin = s.origin;
        self.autowrap = s.autowrap;
        self.g0_lines = s.g0_lines;
        self.g1_lines = s.g1_lines;
        self.shift_out = s.shift_out;
        self.x = clampi(s.x, 0, self.cols - 1);
        self.y = clampi(s.y, 0, self.rows - 1);
        self.wrap_pending = false;
    }

    fn set_alt(&mut self, on: bool, save: bool, clear: bool) {
        if on == self.on_alt {
            return;
        }
        let b = self.blank();
        if on {
            if save {
                self.save_cursor();
            }
            self.on_alt = true;
            if clear {
                self.alt.fill(b);
            }
        } else {
            if clear {
                self.alt.fill(b);
            }
            self.on_alt = false;
            if save {
                self.restore_cursor();
            }
        }
        self.wrap_pending = false;
    }

    // MARK: - Printing

    fn put_char(&mut self, mut c: u32) {
        if (if self.shift_out { self.g1_lines } else { self.g0_lines }) && c < 0x80 {
            c = dec_graphic(c);
        }
        let mut w = vt_char_width(c);
        if w == 0 {
            return;
        }
        if self.wrap_pending {
            if self.autowrap {
                self.x = 0;
                self.linefeed();
            }
            self.wrap_pending = false;
        }
        if w == 2 && self.x == self.cols - 1 {
            // A wide character never straddles the edge: it wraps whole, or overwrites the last cell when wrapping is
            // off.
            if self.autowrap {
                let (b, x, y) = (self.blank(), self.x as usize, self.y);
                self.row(y)[x] = b;
                self.x = 0;
                self.linefeed();
            } else {
                w = 1;
            }
        }
        // A one-column screen has no room for both halves (the C wrote past the row).
        if w == 2 && self.cols < 2 {
            w = 1;
        }
        let (b, pen, insert, cols, x, y) = (self.blank(), self.pen, self.insert, self.cols, self.x, self.y);
        let row = self.row(y);
        let (xu, cu, wu) = (x as usize, cols as usize, w as usize);
        if insert {
            let n = cols - x - w;
            if n > 0 {
                row.copy_within(xu..xu + n as usize, xu + wu);
            }
        }
        // Overwriting half of a wide character blanks its other half.
        if row[xu].attr & VT_WIDE_TAIL != 0 && xu > 0 {
            row[xu - 1] = b;
        }
        if row[xu].attr & VT_WIDE != 0 && xu + 1 < cu {
            row[xu + 1] = b;
        }
        let mut cell = pen;
        cell.ch = c;
        cell.attr &= !(VT_WIDE | VT_WIDE_TAIL);
        if w == 2 {
            if xu + 2 < cu && row[xu + 1].attr & VT_WIDE != 0 {
                row[xu + 2] = b;
            }
            cell.attr |= VT_WIDE;
            row[xu] = cell;
            let tail = VtCell { ch: ' ' as u32, attr: (cell.attr & !VT_WIDE) | VT_WIDE_TAIL, ..cell };
            row[xu + 1] = tail;
        } else {
            row[xu] = cell;
        }
        self.last_char = c;
        if x + w >= cols {
            self.x = cols - 1;
            self.wrap_pending = true;
        } else {
            self.x += w;
        }
    }

    // MARK: - Erasing and editing

    fn erase_cells(&mut self, y: i32, x0: i32, x1: i32) {
        let (x0, x1) = (clampi(x0, 0, self.cols), clampi(x1, 0, self.cols));
        if x1 > x0 {
            let b = self.blank();
            self.row(y)[x0 as usize..x1 as usize].fill(b);
        }
    }
    fn erase_display(&mut self, mode: i32) {
        match mode {
            0 => {
                self.erase_cells(self.y, self.x, self.cols);
                for y in self.y + 1..self.rows {
                    self.erase_cells(y, 0, self.cols);
                }
            }
            1 => {
                for y in 0..self.y {
                    self.erase_cells(y, 0, self.cols);
                }
                self.erase_cells(self.y, 0, self.x + 1);
            }
            2 => {
                for y in 0..self.rows {
                    self.erase_cells(y, 0, self.cols);
                }
            }
            3 => self.clear_scrollback(),
            _ => {}
        }
    }
    fn erase_line(&mut self, mode: i32) {
        match mode {
            0 => self.erase_cells(self.y, self.x, self.cols),
            1 => self.erase_cells(self.y, 0, self.x + 1),
            2 => self.erase_cells(self.y, 0, self.cols),
            _ => {}
        }
    }
    fn insert_chars(&mut self, n: i32) {
        let (x, cols, b, y) = (self.x, self.cols, self.blank(), self.y);
        let n = clampi(n, 1, cols - x) as usize;
        let (xu, cu) = (x as usize, cols as usize);
        let row = self.row(y);
        row.copy_within(xu..cu - n, xu + n);
        row[xu..xu + n].fill(b);
        self.wrap_pending = false;
    }
    fn delete_chars(&mut self, n: i32) {
        let (x, cols, b, y) = (self.x, self.cols, self.blank(), self.y);
        let n = clampi(n, 1, cols - x) as usize;
        let (xu, cu) = (x as usize, cols as usize);
        let row = self.row(y);
        row.copy_within(xu + n..cu, xu);
        row[cu - n..].fill(b);
        self.wrap_pending = false;
    }
    fn insert_lines(&mut self, n: i32) {
        if self.y < self.top || self.y > self.bottom {
            return;
        }
        self.scroll_down(self.y, self.bottom, n);
        self.x = 0;
        self.wrap_pending = false;
    }
    fn delete_lines(&mut self, n: i32) {
        if self.y < self.top || self.y > self.bottom {
            return;
        }
        // Deleting lines inside the screen never feeds the scrollback, even from its first line.
        let height = self.bottom - self.y + 1;
        let n = n.min(height).max(0) as usize;
        let c = self.cols as usize;
        let (y, bottom) = (self.y as usize, self.bottom as usize);
        self.grid_mut().copy_within((y + n) * c..(bottom + 1) * c, y * c);
        let b = self.blank();
        self.fill((bottom + 1 - n) * c, (bottom + 1) * c, b);
        self.x = 0;
        self.wrap_pending = false;
    }

    // MARK: - SGR

    fn sgr(&mut self) {
        let n = if self.nparams > 0 { self.nparams } else { 1 };
        let mut i = 0;
        while i < n {
            let p = if self.nparams > 0 { self.params[i].max(0) } else { 0 };
            let pen = &mut self.pen;
            match p {
                0 => {
                    pen.attr = 0;
                    pen.fg = VT_COLOR_DEFAULT;
                    pen.bg = VT_COLOR_DEFAULT;
                }
                1 => pen.attr |= VT_BOLD,
                2 => pen.attr |= VT_DIM,
                3 => pen.attr |= VT_ITALIC,
                4 | 21 => pen.attr |= VT_UNDERLINE,
                7 => pen.attr |= VT_INVERSE,
                8 => pen.attr |= VT_HIDDEN,
                9 => pen.attr |= VT_STRIKE,
                22 => pen.attr &= !(VT_BOLD | VT_DIM),
                23 => pen.attr &= !VT_ITALIC,
                24 => pen.attr &= !VT_UNDERLINE,
                27 => pen.attr &= !VT_INVERSE,
                28 => pen.attr &= !VT_HIDDEN,
                29 => pen.attr &= !VT_STRIKE,
                39 => pen.fg = VT_COLOR_DEFAULT,
                49 => pen.bg = VT_COLOR_DEFAULT,
                38 | 48 => {
                    let (c, used) = extended_color(&self.params[i..n]);
                    if p == 38 {
                        self.pen.fg = c;
                    } else {
                        self.pen.bg = c;
                    }
                    i += used;
                }
                30..=37 => pen.fg = VT_COLOR_INDEX | (p - 30) as u32,
                40..=47 => pen.bg = VT_COLOR_INDEX | (p - 40) as u32,
                90..=97 => pen.fg = VT_COLOR_INDEX | (p - 90 + 8) as u32,
                100..=107 => pen.bg = VT_COLOR_INDEX | (p - 100 + 8) as u32,
                _ => {}
            }
            i += 1;
        }
    }

    // MARK: - Modes

    fn set_mode(&mut self, on: bool) {
        for i in 0..self.nparams {
            let p = self.params[i];
            if self.private_mark == b'?' {
                match p {
                    1 => self.app_cursor = on,
                    6 => {
                        self.origin = on;
                        self.move_to(0, if on { self.top } else { 0 });
                    }
                    7 => {
                        self.autowrap = on;
                        if !on {
                            self.wrap_pending = false;
                        }
                    }
                    25 => self.cursor_visible = on,
                    47 | 1047 => self.set_alt(on, false, p == 1047 && !on),
                    1048 => {
                        if on {
                            self.save_cursor();
                        } else {
                            self.restore_cursor();
                        }
                    }
                    1049 => self.set_alt(on, true, true),
                    1004 => self.focus_events = on,
                    2004 => self.bracketed = on,
                    9001 => self.win32_input = on,
                    _ => {}
                }
            } else if self.private_mark == 0 {
                if p == 4 {
                    self.insert = on;
                } else if p == 20 {
                    self.newline_mode = on;
                }
            }
        }
    }

    fn device_status(&mut self) {
        let p = if self.nparams > 0 { self.params[0] } else { 0 };
        if p == 5 {
            self.response.extend_from_slice(b"\x1b[0n");
        } else if p == 6 {
            let y = self.y + 1 - if self.origin { self.top } else { 0 };
            let x = self.x.min(self.cols - 1) + 1;
            self.response.extend_from_slice(format!("\x1b[{y};{x}R").as_bytes());
        }
    }

    fn soft_reset(&mut self) {
        self.reset_modes();
        self.saved.pen = self.pen;
        self.saved.x = 0;
        self.saved.y = 0;
    }
    fn full_reset(&mut self) {
        self.on_alt = false;
        self.reset_modes();
        self.reset_tabs();
        let b = self.blank();
        self.main.fill(b);
        self.alt.fill(b);
        self.clear_scrollback();
        self.x = 0;
        self.y = 0;
        self.saved = Saved { pen: self.pen, autowrap: true, ..Saved::default() };
        self.saved_alt = self.saved;
    }

    // MARK: - CSI

    fn param(&self, i: usize, fallback: i32) -> i32 {
        let p = if i < self.nparams { self.params[i] } else { -1 };
        if p <= 0 { fallback } else { p }
    }
    fn next_tab(&self) -> i32 {
        let mut x = self.x + 1;
        while x < self.cols - 1 && !self.tabs[x as usize] {
            x += 1;
        }
        x
    }

    fn csi_dispatch(&mut self, f: u8) {
        if self.private_mark == b'?' && f != b'h' && f != b'l' {
            return;
        }
        if self.private_mark == b'>' {
            // Secondary device attributes: a VT220-class terminal, version 10.
            if f == b'c' {
                self.response.extend_from_slice(b"\x1b[>1;10;0c");
            }
            return;
        }
        if self.private_mark != 0 && self.private_mark != b'?' {
            return;
        }
        if self.inter == b'!' && f == b'p' {
            self.soft_reset();
            return;
        }
        if self.inter != 0 {
            // DECSCUSR (` q`) and the rest change nothing that is drawn.
            return;
        }
        let n = self.param(0, 1);
        let origin_top = if self.origin { self.top } else { 0 };
        match f {
            b'@' => self.insert_chars(n),
            b'A' => self.move_rows(-n),
            b'B' | b'e' => self.move_rows(n),
            b'C' | b'a' => self.move_to(self.x.saturating_add(n), self.y),
            b'D' => self.move_to(self.x.min(self.cols - 1) - n, self.y),
            b'E' => {
                self.move_rows(n);
                self.x = 0;
            }
            b'F' => {
                self.move_rows(-n);
                self.x = 0;
            }
            b'G' | b'`' => self.move_to(n - 1, self.y),
            b'H' | b'f' => self.move_to(self.param(1, 1) - 1, n - 1 + origin_top),
            b'd' => self.move_to(self.x, n - 1 + origin_top),
            b'I' => {
                for _ in 0..n {
                    let x = self.next_tab();
                    self.move_to(x, self.y);
                }
            }
            b'Z' => {
                for _ in 0..n {
                    let mut x = self.x - 1;
                    while x > 0 && !self.tabs[x as usize] {
                        x -= 1;
                    }
                    self.move_to(x, self.y);
                }
            }
            b'J' => self.erase_display(self.param(0, 0)),
            b'K' => self.erase_line(self.param(0, 0)),
            b'L' => self.insert_lines(n),
            b'M' => self.delete_lines(n),
            b'P' => self.delete_chars(n),
            b'S' => self.scroll_up(self.top, self.bottom, n),
            b'T' => self.scroll_down(self.top, self.bottom, n),
            b'X' => {
                self.erase_cells(self.y, self.x, self.x.saturating_add(n));
                self.wrap_pending = false;
            }
            b'b' => {
                if self.last_char != 0 {
                    for _ in 0..n.min(65535) {
                        self.put_char(self.last_char);
                    }
                }
            }
            b'c' => {
                if self.param(0, 0) == 0 {
                    self.response.extend_from_slice(b"\x1b[?62;22c");
                }
            }
            b'g' => {
                if self.param(0, 0) == 3 {
                    self.tabs.fill(false);
                } else if self.x < self.cols {
                    self.tabs[self.x as usize] = false;
                }
            }
            b'h' => self.set_mode(true),
            b'l' => self.set_mode(false),
            b'm' => self.sgr(),
            b'n' => self.device_status(),
            b'r' => {
                let top = self.param(0, 1) - 1;
                let bottom = (self.param(1, self.rows) - 1).min(self.rows - 1);
                if top < bottom {
                    self.top = top;
                    self.bottom = bottom;
                    self.move_to(0, if self.origin { top } else { 0 });
                }
            }
            b's' => self.save_cursor(),
            b'u' => self.restore_cursor(),
            _ => {}
        }
    }

    // MARK: - OSC

    fn osc_dispatch(&mut self) {
        let Some(semi) = self.osc.iter().position(|&c| c == b';') else { return };
        let (code, text) = (&self.osc[..semi], &self.osc[semi + 1..]);
        if code == b"0" || code == b"2" {
            let title = String::from_utf8_lossy(text).into_owned();
            if self.title.as_deref() != Some(title.as_str()) {
                self.title = Some(title);
                self.title_changed = true;
            }
        }
    }
    fn osc_put(&mut self, c: u32) {
        let mut buf = Vec::with_capacity(4);
        push_utf8(&mut buf, c);
        for b in buf {
            if self.osc.len() < OSC_MAX {
                self.osc.push(b);
            }
        }
    }

    // MARK: - The parser

    fn csi_begin(&mut self) {
        self.state = State::Csi;
        self.nparams = 0;
        self.private_mark = 0;
        self.inter = 0;
    }
    fn osc_begin(&mut self) {
        self.state = State::Osc;
        self.osc.clear();
    }

    fn control(&mut self, c: u32) {
        match c {
            0x07 => self.bell = true,
            0x08 => {
                if self.wrap_pending {
                    self.wrap_pending = false;
                } else if self.x > 0 {
                    self.x -= 1;
                }
            }
            0x09 => {
                self.x = clampi(self.next_tab(), 0, self.cols - 1);
                self.wrap_pending = false;
            }
            0x0A..=0x0C => {
                self.linefeed();
                if self.newline_mode {
                    self.x = 0;
                }
            }
            0x0D => {
                self.x = 0;
                self.wrap_pending = false;
            }
            0x0E => self.shift_out = true,
            0x0F => self.shift_out = false,
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, c: u32) {
        self.state = State::Ground;
        let Ok(c) = u8::try_from(c) else { return };
        match c {
            b'[' => self.csi_begin(),
            b']' => self.osc_begin(),
            b'P' | b'X' | b'^' | b'_' => self.state = State::Str,
            b'(' | b')' => {
                self.state = State::Charset;
                self.charset_target = if c == b'(' { 0 } else { 1 };
            }
            b'*' | b'+' => {
                self.state = State::Charset;
                self.charset_target = 2;
            }
            b'#' | b'%' | b' ' => self.state = State::EscInter,
            b'7' => self.save_cursor(),
            b'8' => self.restore_cursor(),
            b'D' => self.linefeed(),
            b'E' => {
                self.x = 0;
                self.linefeed();
            }
            b'H' => {
                if self.x < self.cols {
                    self.tabs[self.x as usize] = true;
                }
            }
            b'M' => self.reverse_index(),
            b'c' => self.full_reset(),
            b'=' => self.app_keypad = true,
            b'>' => self.app_keypad = false,
            _ => {}
        }
    }

    fn feed(&mut self, c: u32) {
        // CAN and SUB abandon a sequence; ESC starts a new one from anywhere but inside a string, where it may begin ST.
        if c == 0x18 || c == 0x1A {
            self.state = State::Ground;
            return;
        }
        match self.state {
            State::Ground => {
                if c == 0x1B {
                    self.state = State::Esc;
                } else if c < 0x20 || c == 0x7F {
                    self.control(c);
                } else if (0x80..0xA0).contains(&c) {
                    if c == 0x9B {
                        self.csi_begin();
                    } else if c == 0x9D {
                        self.osc_begin();
                    }
                } else {
                    self.put_char(c);
                }
            }
            State::Esc => {
                if c == 0x1B {
                    return;
                }
                if c < 0x20 {
                    self.control(c);
                    return;
                }
                self.esc_dispatch(c);
            }
            State::EscInter => {
                if c >= 0x30 {
                    self.state = State::Ground;
                }
            }
            State::Charset => {
                if self.charset_target == 0 {
                    self.g0_lines = c == u32::from(b'0');
                } else if self.charset_target == 1 {
                    self.g1_lines = c == u32::from(b'0');
                }
                self.state = State::Ground;
            }
            State::Csi => self.csi_feed(c),
            State::Osc => {
                if c == 0x07 || c == 0x9C {
                    self.osc_dispatch();
                    self.state = State::Ground;
                } else if c == 0x1B {
                    self.state = State::OscEsc;
                } else if c >= 0x20 {
                    self.osc_put(c);
                }
            }
            State::OscEsc => {
                if c == u32::from(b'\\') {
                    self.osc_dispatch();
                    self.state = State::Ground;
                } else {
                    self.state = State::Esc;
                    self.feed(c);
                }
            }
            State::Str => {
                if c == 0x1B {
                    self.state = State::StrEsc;
                } else if c == 0x9C || c == 0x07 {
                    self.state = State::Ground;
                }
            }
            State::StrEsc => self.state = if c == u32::from(b'\\') { State::Ground } else { State::Str },
        }
    }

    fn csi_feed(&mut self, c: u32) {
        if c == 0x1B {
            self.state = State::Esc;
            return;
        }
        if c < 0x20 {
            self.control(c);
            return;
        }
        match c {
            0x30..=0x39 => {
                if self.nparams == 0 {
                    self.nparams = 1;
                    self.params[0] = -1;
                }
                let p = &mut self.params[self.nparams - 1];
                if *p < 0 {
                    *p = 0;
                }
                if *p < 100000 {
                    *p = *p * 10 + (c - 0x30) as i32;
                }
            }
            0x3A | 0x3B => {
                // An empty parameter counts, so `CSI ;5H` is row default, column 5; -1 marks one left empty.
                if self.nparams == 0 {
                    self.nparams = 1;
                    self.params[0] = -1;
                }
                if self.nparams < MAX_PARAMS {
                    self.params[self.nparams] = -1;
                    self.nparams += 1;
                }
            }
            0x3C..=0x3F => {
                if self.nparams == 0 {
                    self.private_mark = c as u8;
                }
            }
            0x20..=0x2F => self.inter = c as u8,
            0x40..=0x7E => {
                for p in &mut self.params[..self.nparams] {
                    if *p < 0 {
                        *p = 0;
                    }
                }
                self.state = State::Ground;
                self.csi_dispatch(c as u8);
            }
            _ => self.state = State::Ground,
        }
    }

    /// Feeds bytes as the program printed them; UTF-8 and escape sequences may be split across calls.
    pub fn write(&mut self, data: &[u8]) {
        for &b in data {
            if self.utf8_need > 0 {
                if b & 0xC0 == 0x80 {
                    self.utf8_cp = self.utf8_cp << 6 | u32::from(b & 0x3F);
                    self.utf8_need -= 1;
                    if self.utf8_need == 0 {
                        let cp = self.utf8_cp;
                        let valid = (0x80..=0x10FFFF).contains(&cp) && !(0xD800..=0xDFFF).contains(&cp);
                        self.feed(if valid { cp } else { 0xFFFD });
                    }
                    continue;
                }
                // A sequence cut short: what it had becomes one replacement character and this byte starts afresh.
                self.utf8_need = 0;
                self.feed(0xFFFD);
            }
            if b < 0x80 {
                self.feed(u32::from(b));
            } else if b & 0xE0 == 0xC0 {
                self.utf8_cp = u32::from(b & 0x1F);
                self.utf8_need = 1;
            } else if b & 0xF0 == 0xE0 {
                self.utf8_cp = u32::from(b & 0x0F);
                self.utf8_need = 2;
            } else if b & 0xF8 == 0xF0 {
                self.utf8_cp = u32::from(b & 0x07);
                self.utf8_need = 3;
            } else {
                self.feed(0xFFFD);
            }
        }
    }

    // MARK: - Resizing

    fn regrid(&self, old: &[VtCell], cols: i32, rows: i32, shift: i32) -> Vec<VtCell> {
        let b = VtCell { ch: ' ' as u32, fg: VT_COLOR_DEFAULT, bg: VT_COLOR_DEFAULT, attr: 0 };
        let (cu, oc) = (cols as usize, self.cols as usize);
        let mut grid = vec![b; cu * rows as usize];
        let keep = cu.min(oc);
        for y in 0..rows {
            let from = y + shift;
            if from < 0 || from >= self.rows {
                continue;
            }
            let (to, from) = (y as usize * cu, from as usize * oc);
            grid[to..to + keep].copy_from_slice(&old[from..from + keep]);
            // A wide character cut in half at the new edge goes.
            if keep < oc && keep > 0 && grid[to + keep - 1].attr & VT_WIDE != 0 {
                grid[to + keep - 1] = b;
            }
        }
        grid
    }

    /// A new size; the cursor's line stays on screen, lines pushed off the top go to the scrollback.
    pub fn resize(&mut self, cols: i32, rows: i32) {
        let (cols, rows) = (cols.max(1), rows.max(1));
        if cols == self.cols && rows == self.rows {
            return;
        }
        // Lines above a cursor that would fall off the bottom move into the scrollback, as the screen shrinks from the
        // top.
        let shift = if self.y >= rows { self.y - rows + 1 } else { 0 };
        if shift > 0 && !self.on_alt {
            for y in 0..shift {
                self.push_scrollback(y as usize);
            }
        }
        let (alt_shift, main_shift) = if self.on_alt { (shift, 0) } else { (0, shift) };
        self.main = self.regrid(&self.main, cols, rows, main_shift);
        self.alt = self.regrid(&self.alt, cols, rows, alt_shift);
        self.tabs = vec![false; cols as usize];
        self.cols = cols;
        self.rows = rows;
        self.reset_tabs();
        self.top = 0;
        self.bottom = rows - 1;
        self.y = clampi(self.y - shift, 0, rows - 1);
        self.x = clampi(self.x, 0, cols - 1);
        self.wrap_pending = false;
        self.saved.x = clampi(self.saved.x, 0, cols - 1);
        self.saved.y = clampi(self.saved.y - main_shift, 0, rows - 1);
        self.saved_alt.x = clampi(self.saved_alt.x, 0, cols - 1);
        self.saved_alt.y = clampi(self.saved_alt.y - alt_shift, 0, rows - 1);
    }

    // MARK: - Text

    /// The text of a range, row by row, trailing blanks dropped and rows joined with CRLF; rows as for
    /// [`Vt::line`], the end column exclusive.
    pub fn text(&self, y0: i32, x0: i32, y1: i32, x1: i32) -> String {
        let mut s = Vec::new();
        for y in y0..=y1 {
            let row = self.line(y);
            let width = row.map_or(0, |r| r.len() as i32);
            let from = if y == y0 { x0 } else { 0 };
            let to = (if y == y1 { x1 } else { width }).min(width);
            let line_start = s.len();
            if let Some(row) = row {
                for x in from.max(0)..to {
                    let cell = row[x as usize];
                    if cell.attr & VT_WIDE_TAIL != 0 {
                        continue;
                    }
                    push_utf8(&mut s, if cell.ch != 0 { cell.ch } else { ' ' as u32 });
                }
            }
            while s.len() > line_start && s.last() == Some(&b' ') {
                s.pop();
            }
            if y < y1 {
                s.extend_from_slice(b"\r\n");
            }
        }
        String::from_utf8(s).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
    }
}

/// 38;5;N or 38;2;R;G;B from `p` (which starts at the 38 or 48), with how many parameters past it were read.
fn extended_color(p: &[i32]) -> (u32, usize) {
    let n = p.len();
    if n >= 3 && p[1] == 5 {
        return (VT_COLOR_INDEX | clampi(p[2], 0, 255) as u32, 2);
    }
    if n >= 2 && p[1] == 2 {
        let at = |i: usize| if n > i { clampi(p[i], 0, 255) as u32 } else { 0 };
        return (VT_COLOR_RGB | at(2) << 16 | at(3) << 8 | at(4), 4);
    }
    (VT_COLOR_DEFAULT, n - 1)
}

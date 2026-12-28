//! Reading the text field a person is typing in, typing into it, and
//! watching keys before the front app sees them. Writing help is built on
//! these three; this file decides nothing about what to suggest.

/// Marks a key press Misa posted itself. macOS carries this number on the
/// event (`kCGEventSourceUserData`), so a tap can tell Misa's typing from
/// the person's. The value spells "MISA" in ASCII.
pub const OWN_EVENT_MARK: i64 = 0x4D49_5341;

/// True for a key press that carries Misa's mark. Every tap skips these: the
/// recorder must not store them as typing, and the writing tap must not
/// answer its own keys.
pub fn is_own_event(user_data: i64) -> bool {
    user_data == OWN_EVENT_MARK
}

/// A rectangle on screen, in points, measured from the top-left corner of
/// the main display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// What a field is for, as far as the app says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Purpose {
    Prose,
    /// A search or find box.
    Search,
    /// A browser's address bar.
    Address,
    #[default]
    Unknown,
}

/// What an app says about a field besides its text.
#[derive(Debug, Clone, Default)]
pub struct FieldLabels {
    pub role: String,
    pub subrole: String,
    /// Placeholder, title and description. Read for `purpose` only, and
    /// never kept: a label can hold private text.
    pub names: Vec<String>,
    /// A browser's own control, outside any web page.
    pub browser_control: bool,
}

/// True for a field that holds one line whatever its height.
pub fn is_one_line(role: &str) -> bool {
    matches!(role, "AXTextField" | "AXComboBox")
}

pub fn purpose(field: &FieldLabels) -> Purpose {
    if field.subrole == "AXSearchField" {
        return Purpose::Search;
    }
    if is_one_line(&field.role) {
        if field.browser_control {
            return Purpose::Address;
        }
        let asks = |name: &String| {
            name.split(|c: char| !c.is_alphanumeric())
                .any(|word| word.eq_ignore_ascii_case("search") || word.eq_ignore_ascii_case("find"))
        };
        return if field.names.iter().any(asks) { Purpose::Search } else { Purpose::Prose };
    }
    if field.role == "AXTextArea" {
        Purpose::Prose
    } else {
        Purpose::Unknown
    }
}

/// How the text before the cursor is drawn, as far as the app says.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TextStyle {
    pub font: Option<String>,
    /// In points.
    pub size: Option<f64>,
    /// Red, green, blue and opacity, each 0 to 1.
    pub colour: Option<[f64; 4]>,
}

/// What is known about the element with keyboard focus.
#[derive(Debug, Clone, PartialEq)]
pub struct FocusedField {
    pub pid: i32,
    /// Bundle identifier such as `com.apple.TextEdit`; empty when unknown.
    pub app_id: String,
    pub app_name: String,
    pub role: String,
    pub purpose: Purpose,
    /// A password field. Its text is never read.
    pub secure: bool,
    pub private_window: bool,
    /// False when the app gave no text or no cursor place. `before`, `after`
    /// and `selected` are then empty.
    pub readable: bool,
    pub before: String,
    pub after: String,
    pub selected: String,
    /// Where the cursor is drawn: a box of no width, as tall as the line.
    pub caret: Option<ScreenRect>,
    /// True when the app did not say where the cursor is and `caret` is a
    /// guess from the field's frame.
    pub caret_estimated: bool,
    /// Which question gave `caret`: "before", "after", "marker",
    /// "empty-range", "previous-marker" or "estimate"; empty when the field
    /// has no frame and no cursor place.
    pub caret_step: &'static str,
    /// The box of the selected text; `None` when nothing is selected or the
    /// app did not place it.
    pub selection_rect: Option<ScreenRect>,
    /// The whole field.
    pub frame: Option<ScreenRect>,
    pub style: TextStyle,
}

/// Whether a box an app gave for text near the cursor can be a real place.
/// Apps that cannot place a range answer with an empty box, the screen
/// corner, or a whole line.
pub fn plausible_bounds(rect: ScreenRect, one_character: bool) -> bool {
    [rect.x, rect.y, rect.width, rect.height].iter().all(|n| n.is_finite())
        && (rect.x != 0.0 || rect.y != 0.0)
        && rect.height > 0.0
        && rect.height < 400.0
        && !(one_character && rect.width > 100.0)
}

/// Whether a box an app gave for the empty range at the cursor can be the
/// cursor. A web app asked about the end of its text answers with the box of
/// the whole field. A cursor is never wider than it is tall, and never
/// covers most of its field.
fn plausible_caret(rect: ScreenRect, field: Option<ScreenRect>) -> bool {
    let covers_field =
        field.is_some_and(|field| rect.width > field.width / 2.0 && rect.height > field.height / 2.0);
    plausible_bounds(rect, false) && rect.width <= rect.height && !covers_field
}

fn is_line_break(ch: char) -> bool {
    matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// The questions `caret_from_bounds` puts to the focused element.
pub trait CaretLookups {
    /// The box of `length` UTF-16 units of text starting at `location`.
    fn range_bounds(&mut self, location: usize, length: usize) -> Option<ScreenRect>;
    /// The box of the line the cursor is on.
    fn line_bounds(&mut self) -> Option<ScreenRect>;
    /// The box of the empty range at the cursor, found by text marker.
    fn marker_bounds(&mut self) -> Option<ScreenRect>;
    /// The box from the text marker before the cursor to the cursor.
    fn previous_marker_bounds(&mut self) -> Option<ScreenRect>;
    /// The box of the whole field, when it is known.
    fn field_frame(&mut self) -> Option<ScreenRect> {
        None
    }
}

fn leading_edge(rect: ScreenRect) -> ScreenRect {
    ScreenRect { width: 0.0, ..rect }
}

fn trailing_edge(rect: ScreenRect) -> ScreenRect {
    ScreenRect { x: rect.x + rect.width, width: 0.0, ..rect }
}

fn on_one_line(a: ScreenRect, b: ScreenRect) -> bool {
    a.y < b.y + b.height && b.y < a.y + a.height
}

fn middle_is_on(rect: ScreenRect, line: ScreenRect) -> bool {
    let middle = rect.y + rect.height / 2.0;
    line.y <= middle && middle <= line.y + line.height
}

/// Finds the cursor from the boxes an app gives for text near it, and names
/// the question that answered. `location` is the cursor in UTF-16 units,
/// `before` and `after` the characters on each side of it.
///
/// The characters beside the cursor are asked first, because many apps do
/// not answer for an empty range. A line break before the cursor is skipped:
/// its box is on the line above. After other white space the character
/// after the cursor is believed first, because apps give a space at a line
/// wrap a box on the line it ends. When the two characters are on different
/// lines, the app is asked which line the cursor is on.
pub fn caret_from_bounds(
    before: Option<char>,
    after: Option<char>,
    location: usize,
    lookups: &mut dyn CaretLookups,
) -> Option<(ScreenRect, &'static str)> {
    let field = lookups.field_frame();
    let character = |rect: &ScreenRect| Some(*rect) != field && plausible_bounds(*rect, true);
    let after_line_break = before.is_some_and(is_line_break);
    let before_box = before
        .filter(|_| !after_line_break)
        .and_then(|ch| {
            let units = ch.len_utf16();
            lookups.range_bounds(location.checked_sub(units)?, units)
        })
        .filter(character);
    let after_box = after
        .and_then(|ch| lookups.range_bounds(location, ch.len_utf16()))
        .filter(character);
    match (before_box, after_box) {
        (Some(a), Some(b)) => {
            let mut use_after = before.is_some_and(char::is_whitespace);
            if !on_one_line(a, b) {
                if let Some(line) = lookups.line_bounds().filter(|rect| plausible_bounds(*rect, false)) {
                    if middle_is_on(a, line) != middle_is_on(b, line) {
                        use_after = middle_is_on(b, line);
                    }
                }
            }
            return Some(if use_after { (leading_edge(b), "after") } else { (trailing_edge(a), "before") });
        }
        (Some(a), None) => return Some((trailing_edge(a), "before")),
        (None, Some(b)) => return Some((leading_edge(b), "after")),
        (None, None) => {}
    }
    if let Some(rect) = lookups.marker_bounds().filter(|rect| plausible_caret(*rect, field)) {
        return Some((leading_edge(rect), "marker"));
    }
    if let Some(rect) = lookups.range_bounds(location, 0).filter(|rect| plausible_caret(*rect, field)) {
        return Some((leading_edge(rect), "empty-range"));
    }
    if after_line_break {
        return None;
    }
    lookups
        .previous_marker_bounds()
        .filter(character)
        .map(|rect| (trailing_edge(rect), "previous-marker"))
}

/// One leaf an app draws a field's text with.
#[derive(Debug, Clone, PartialEq)]
pub enum Piece {
    /// A run of text.
    Text(String),
    /// A line with nothing on it.
    EmptyLine(ScreenRect),
    /// Something in the text that is not text, such as a picture.
    Object(ScreenRect),
}

/// The pieces could not all be read, or reading them took too long.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Unread;

/// The questions `caret_from_pieces` puts to the leaves under a field.
pub trait PieceLookups {
    /// The selection ends on the field itself, not in a run of text.
    fn field_marker(&self) -> bool {
        false
    }

    /// The piece `n` places back from the last one, or `None` when there are
    /// fewer pieces than that. Asked in order from 0.
    fn piece_from_last(&mut self, n: usize) -> Result<Option<Piece>, Unread>;
    /// The box of `length` UTF-16 units starting at `location` in piece `n`.
    fn piece_range_bounds(&mut self, n: usize, location: usize, length: usize) -> Option<ScreenRect>;
}

const MOST_PIECES: usize = 64;
/// How many characters before the cursor must also match its piece.
const CHECKED_BEFORE: usize = 8;
const PICTURE: char = '\u{FFFC}';

/// Line breaks and the stand-in for a picture are in a field's text but in
/// none of its pieces of text.
fn is_drawn(ch: char) -> bool {
    !is_line_break(ch) && ch != PICTURE
}

/// A web app draws a space at the end of a line as a no-break space.
fn same_character(a: char, b: char) -> bool {
    let plain = |ch| if ch == '\u{A0}' { ' ' } else { ch };
    plain(a) == plain(b)
}

/// One thing the pieces draw, read back from the end of the field.
enum Mark {
    /// A character, with its piece and its place there in UTF-16 units.
    Char { ch: char, piece: usize, location: usize },
    Picture(ScreenRect),
    EmptyLine(ScreenRect),
    /// There is nothing before this.
    Start,
}

struct Marks<'a> {
    lookups: &'a mut dyn PieceLookups,
    pieces_read: usize,
    /// The characters not yet given of the piece of text being read.
    text: Vec<(usize, char)>,
}

impl Marks<'_> {
    /// The mark before the last one given. `None` when a piece cannot be
    /// read or too many have been.
    fn next(&mut self) -> Option<Mark> {
        loop {
            if let Some((location, ch)) = self.text.pop() {
                return Some(Mark::Char { ch, piece: self.pieces_read - 1, location });
            }
            if self.pieces_read == MOST_PIECES {
                return None;
            }
            let piece = self.lookups.piece_from_last(self.pieces_read).ok()?;
            self.pieces_read += 1;
            match piece {
                None => return Some(Mark::Start),
                Some(Piece::EmptyLine(rect)) => return Some(Mark::EmptyLine(rect)),
                Some(Piece::Object(rect)) => return Some(Mark::Picture(rect)),
                Some(Piece::Text(text)) => {
                    let mut location = 0;
                    self.text = text
                        .chars()
                        .filter_map(|ch| {
                            let at = location;
                            location += ch.len_utf16();
                            is_drawn(ch).then_some((at, ch))
                        })
                        .collect();
                }
            }
        }
    }

    /// The next mark that is not an empty line.
    fn next_drawn(&mut self) -> Option<Mark> {
        loop {
            match self.next()? {
                Mark::EmptyLine(_) => {}
                mark => return Some(mark),
            }
        }
    }
}

fn line_breaks(chars: impl Iterator<Item = char>) -> usize {
    chars.take_while(|ch| is_line_break(*ch)).count()
}

/// Finds the cursor from the leaves under the field, for an app whose field
/// places no text itself: a web app's editable box. `before` and `after`
/// are the field's text on each side of the cursor.
///
/// The pieces are walked back from the last one and matched against `after`
/// until the cursor is reached, so the cost grows with the cursor's distance
/// from the end of the text. There is no answer when a piece does not match
/// the text, when a piece cannot be read, or when the pieces leave more than
/// one place the cursor could be.
pub fn caret_from_pieces(
    before: &str,
    after: &str,
    lookups: &mut dyn PieceLookups,
) -> Option<(ScreenRect, &'static str)> {
    let at_line_start = before.chars().last().map_or(true, is_line_break);
    let on_empty_line = at_line_start && after.chars().next().map_or(true, is_line_break);
    let mut wanted: Vec<char> = after.chars().filter(|ch| !is_line_break(*ch)).collect();
    // At the start of a line with text on it, the cursor is before this.
    let first_after = (at_line_start && !on_empty_line).then(|| wanted.remove(0));
    let mut marks = Marks { lookups, pieces_read: 0, text: Vec::new() };
    for want in wanted.into_iter().rev() {
        match marks.next_drawn()? {
            Mark::Char { ch, .. } if same_character(ch, want) => {}
            Mark::Picture(_) if want == PICTURE => {}
            _ => return None,
        }
    }
    let place = |rect: ScreenRect, edge: fn(ScreenRect) -> ScreenRect, step| {
        plausible_bounds(rect, false).then(|| (edge(rect), step))
    };
    if on_empty_line {
        // The empty lines around the cursor's are drawn alike, so its line
        // is known only when there are as many as the text says.
        let mut lines = Vec::new();
        let mut previous = marks.next()?;
        while let Mark::EmptyLine(rect) = previous {
            lines.push(rect);
            previous = marks.next()?;
        }
        // An empty web editor can expose its one blank paragraph as a newline.
        if matches!(previous, Mark::Start) && lines.len() == 1 && before == "\n" && after.is_empty() {
            return place(lines[0], leading_edge, "empty-line");
        }
        let count = |all: usize, breaks: usize| if breaks == all { breaks } else { breaks - 1 };
        let below = count(after.chars().count(), line_breaks(after.chars()));
        let above = count(before.chars().count(), line_breaks(before.chars().rev()));
        if lines.len() != below + 1 + above {
            return None;
        }
        return place(lines[below], leading_edge, "empty-line");
    }
    let (beside, edge): (char, fn(ScreenRect) -> ScreenRect) = match first_after {
        Some(first) => (first, leading_edge),
        None => (before.chars().last()?, trailing_edge),
    };
    match marks.next_drawn()? {
        // A final image can appear as a newline in the value. The text
        // offset alone is identical on both sides of that image.
        Mark::Picture(rect) if after == "\n" && marks.lookups.field_marker() => {
            place(rect, trailing_edge, "text-piece")
        }
        Mark::Picture(rect) if beside == PICTURE => place(rect, edge, "text-piece"),
        Mark::Char { ch, piece, location } if same_character(ch, beside) => {
            if first_after.is_none() {
                let earlier = before.chars().rev().skip(1).filter(|ch| !is_line_break(*ch));
                let in_piece = marks.text.iter().rev().map(|(_, ch)| *ch);
                let matches = in_piece
                    .zip(earlier.take_while(|ch| *ch != PICTURE))
                    .take(CHECKED_BEFORE)
                    .all(|(have, want)| same_character(have, want));
                if !matches {
                    return None;
                }
            }
            marks
                .lookups
                .piece_range_bounds(piece, location, ch.len_utf16())
                .filter(|rect| plausible_bounds(*rect, true))
                .map(|rect| (edge(rect), "text-piece"))
        }
        _ => None,
    }
}

/// What `TreePieces` reads from the elements under a field.
pub trait PieceTree {
    type Node;
    /// The elements directly under `node`, in reading order.
    fn children(&mut self, node: &Self::Node) -> Result<Vec<Self::Node>, Unread>;
    fn role(&mut self, node: &Self::Node) -> Result<String, Unread>;
    /// The text of an element whose role is text.
    fn text(&mut self, node: &Self::Node) -> Result<String, Unread>;
    fn frame(&mut self, node: &Self::Node) -> Result<ScreenRect, Unread>;
    /// The box of `length` UTF-16 units starting at `location` in a text element.
    fn range_bounds(&mut self, node: &Self::Node, location: usize, length: usize) -> Option<ScreenRect>;
    /// Whether there is still time to ask more.
    fn in_time(&mut self) -> bool;
}

const MOST_ELEMENTS: usize = 256;
const DEEPEST_PIECE: usize = 8;

/// The leaves under a field, read one at a time from the last. Anything
/// that cannot be read ends the reading: a piece left out would move every
/// piece before it.
pub struct TreePieces<T: PieceTree> {
    tree: T,
    field_marker: bool,
    waiting: Vec<(T::Node, usize)>,
    found: Vec<T::Node>,
    seen: usize,
}

impl<T: PieceTree> TreePieces<T> {
    pub fn under(mut tree: T, field: &T::Node) -> Result<Self, Unread> {
        let waiting = tree.children(field)?.into_iter().map(|node| (node, 1)).collect();
        Ok(Self { tree, field_marker: false, waiting, found: Vec::new(), seen: 0 })
    }
}

impl<T: PieceTree> PieceLookups for TreePieces<T> {
    fn field_marker(&self) -> bool {
        self.field_marker
    }

    fn piece_from_last(&mut self, n: usize) -> Result<Option<Piece>, Unread> {
        if n != self.found.len() {
            return Err(Unread);
        }
        while let Some((node, depth)) = self.waiting.pop() {
            self.seen += 1;
            if self.seen > MOST_ELEMENTS || !self.tree.in_time() {
                return Err(Unread);
            }
            let role = self.tree.role(&node)?;
            if role == "AXStaticText" {
                let text = self.tree.text(&node)?;
                self.found.push(node);
                return Ok(Some(Piece::Text(text)));
            }
            let children = self.tree.children(&node)?;
            if !children.is_empty() {
                if depth == DEEPEST_PIECE {
                    return Err(Unread);
                }
                self.waiting.extend(children.into_iter().map(|child| (child, depth + 1)));
                continue;
            }
            let rect = self.tree.frame(&node)?;
            self.found.push(node);
            return Ok(Some(if role == "AXGroup" { Piece::EmptyLine(rect) } else { Piece::Object(rect) }));
        }
        Ok(None)
    }

    fn piece_range_bounds(&mut self, n: usize, location: usize, length: usize) -> Option<ScreenRect> {
        if !self.tree.in_time() {
            return None;
        }
        self.tree.range_bounds(self.found.get(n)?, location, length)
    }
}

/// Where the cursor is in `value`, as a byte offset, given the text the app
/// says is before the cursor. A web app counts the cursor's place without
/// the line breaks between paragraphs or the pictures that `value` has, so
/// its number cannot be used on `value` directly.
pub fn cursor_in_value(value: &str, before: &str) -> Option<usize> {
    let mut have = value.char_indices().peekable();
    let mut wanted = before.chars().peekable();
    loop {
        let Some(&want) = wanted.peek() else {
            return Some(have.peek().map_or(value.len(), |(at, _)| *at));
        };
        match have.peek() {
            Some(&(_, ch)) if same_character(ch, want) => {
                have.next();
                wanted.next();
            }
            Some(&(_, ch)) if !is_drawn(ch) => {
                have.next();
            }
            _ if !is_drawn(want) => {
                wanted.next();
            }
            _ => return None,
        }
    }
}

const ESTIMATED_INSET: f64 = 4.0;
const ESTIMATED_LINE_HEIGHT: f64 = 16.25;

/// A guess at the cursor for an app that does not say where it is: the
/// start of the field's first line.
pub fn estimated_caret(frame: ScreenRect) -> ScreenRect {
    let height = ESTIMATED_LINE_HEIGHT.min(frame.height);
    let y = if frame.height <= ESTIMATED_LINE_HEIGHT * 2.0 {
        frame.y + (frame.height - height) / 2.0
    } else {
        frame.y + ESTIMATED_INSET
    };
    ScreenRect { x: frame.x + ESTIMATED_INSET, y, width: 0.0, height }
}

/// The web engine an app is built on, which decides how it is asked to
/// build the text tree that cursor places are read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebEngine {
    Electron,
    /// A Chromium browser, or an app that embeds one.
    Chromium,
    Other,
}

/// Tells the engine from the names in an app bundle's `Contents/Frameworks`.
pub fn web_engine_of(framework_names: impl IntoIterator<Item = impl AsRef<str>>) -> WebEngine {
    let mut engine = WebEngine::Other;
    for name in framework_names {
        match name.as_ref() {
            "Electron Framework.framework" => return WebEngine::Electron,
            name if name.ends_with(" Framework.framework") => engine = WebEngine::Chromium,
            _ => {}
        }
    }
    engine
}

/// The engine of the app bundle at `bundle`.
pub fn web_engine_at(bundle: &std::path::Path) -> WebEngine {
    let Ok(entries) = std::fs::read_dir(bundle.join("Contents/Frameworks")) else {
        return WebEngine::Other;
    };
    web_engine_of(entries.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()))
}

/// Which accessibility switches to set on an app so it builds its text tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextTreeAsk {
    /// `AXManualAccessibility`, which only Electron answers.
    pub manual: bool,
    /// `AXEnhancedUserInterface`, which tells the app a screen reader runs.
    /// It can change how an app behaves, so it is set only where needed.
    pub enhanced: bool,
}

/// Apps that build their text tree only for `AXEnhancedUserInterface`.
pub const ENHANCED_APPS: &[&str] = &[
    "com.tinyspeck.slackmacgap",
    "com.google.Chrome",
    "com.google.Chrome.beta",
    "com.google.Chrome.canary",
    "org.chromium.Chromium",
    "com.microsoft.edgemac",
    "com.brave.Browser",
    "company.thebrowser.Browser",
    "com.vivaldi.Vivaldi",
    "com.operasoftware.Opera",
    "org.mozilla.firefox",
    "com.hnc.Discord",
    "notion.id",
    "com.linear",
    "md.obsidian",
    "com.microsoft.teams2",
    "com.microsoft.Word",
    "com.microsoft.Outlook",
];

/// True for an app in `ENHANCED_APPS`.
pub fn wants_enhanced(bundle_id: &str) -> bool {
    ENHANCED_APPS.contains(&bundle_id)
}

/// `compatibility` is the app's own rule asking for the stronger switch.
pub fn text_tree_ask(engine: WebEngine, bundle_id: &str, compatibility: bool) -> TextTreeAsk {
    TextTreeAsk {
        manual: engine == WebEngine::Electron,
        enhanced: compatibility || engine == WebEngine::Chromium || wants_enhanced(bundle_id),
    }
}

const FIRST_RETRY_WAIT_MS: u64 = 250;
const LONGEST_RETRY_WAIT_MS: u64 = 2_000;
const GIVE_UP_AFTER_MS: u64 = 10_000;

/// When one app may be asked for its text tree again. An app that is still
/// starting does not answer the first request, so the request is repeated
/// after a wait that doubles each time, until it goes through or 10 s have
/// passed since the first try. Times are milliseconds on any steady clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextTreeRetry {
    first_try_ms: Option<u64>,
    next_try_ms: u64,
    wait_ms: u64,
    finished: bool,
}

impl TextTreeRetry {
    /// True when a try may be made at `now_ms`; the wait before the next
    /// one starts then.
    pub fn start_try(&mut self, now_ms: u64) -> bool {
        let first = *self.first_try_ms.get_or_insert(now_ms);
        if self.finished || now_ms < self.next_try_ms {
            return false;
        }
        if now_ms.saturating_sub(first) >= GIVE_UP_AFTER_MS {
            self.finished = true;
            return false;
        }
        self.wait_ms = if self.wait_ms == 0 { FIRST_RETRY_WAIT_MS } else { (self.wait_ms * 2).min(LONGEST_RETRY_WAIT_MS) };
        self.next_try_ms = now_ms + self.wait_ms;
        true
    }

    /// The request went through, or can never go through: no more tries.
    pub fn finish(&mut self) {
        self.finished = true;
    }
}

/// The modifier keys held with a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Held {
    pub control: bool,
    pub option: bool,
    pub shift: bool,
    pub command: bool,
}

/// One thing the key tap saw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TapEvent {
    /// A key went down. `code` is the macOS virtual key code.
    KeyDown { code: u16, held: Held, repeat: bool },
    /// A modifier key went down or up. `code` names which one.
    Modifier { code: u16, held: Held },
    MouseDown,
    MouseUp,
}

/// What the tap does with a key press. Mouse and modifier events always
/// pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The front app gets the key.
    Pass,
    /// The front app never sees the key.
    Swallow,
    /// The front app gets the key with no modifier held.
    PassWithoutModifiers,
}

/// Splits a field's text at a cursor given in UTF-16 units, which is how
/// macOS counts. Returns the text before the selection, the selection, and
/// the text after it. `None` when the range does not fit the text.
pub fn split_at_utf16(text: &str, location: usize, length: usize) -> Option<(&str, &str, &str)> {
    let end = location.checked_add(length)?;
    let mut units = 0usize;
    let (mut start_at, mut end_at) = (None, None);
    for (at, ch) in text.char_indices() {
        if units == location {
            start_at = Some(at);
        }
        if units == end {
            end_at = Some(at);
        }
        units += ch.len_utf16();
    }
    if units == location {
        start_at = Some(text.len());
    }
    if units == end {
        end_at = Some(text.len());
    }
    let (start_at, end_at) = (start_at?, end_at?);
    Some((&text[..start_at], &text[start_at..end_at], &text[end_at..]))
}

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{
    ask_for_text_tree, front_app_id, paste_target, press_backspace, press_key, read_focused_field, run_key_tap,
    type_text,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_mark_counts_as_misas_own_key() {
        assert!(is_own_event(OWN_EVENT_MARK));
        assert!(!is_own_event(0));
        assert!(!is_own_event(OWN_EVENT_MARK + 1));
    }

    #[test]
    fn text_splits_at_a_cursor_counted_in_utf16_units() {
        assert_eq!(split_at_utf16("hello", 2, 0), Some(("he", "", "llo")));
        assert_eq!(split_at_utf16("hello", 5, 0), Some(("hello", "", "")));
        assert_eq!(split_at_utf16("hello", 1, 3), Some(("h", "ell", "o")));
        // An emoji is two UTF-16 units and four bytes.
        assert_eq!(split_at_utf16("a😀b", 3, 0), Some(("a😀", "", "b")));
        assert_eq!(split_at_utf16("a😀b", 1, 2), Some(("a", "😀", "b")));
        assert_eq!(split_at_utf16("", 0, 0), Some(("", "", "")));
    }

    #[test]
    fn a_cursor_outside_the_text_or_inside_a_character_is_refused() {
        assert_eq!(split_at_utf16("hello", 6, 0), None);
        assert_eq!(split_at_utf16("hello", 4, 3), None);
        assert_eq!(split_at_utf16("a😀b", 2, 0), None);
        assert_eq!(split_at_utf16("abc", usize::MAX, 2), None);
    }
    const CHAR: ScreenRect = ScreenRect { x: 100.0, y: 50.0, width: 8.0, height: 18.0 };

    #[test]
    fn bounds_an_app_made_up_are_refused() {
        assert!(plausible_bounds(CHAR, true));
        assert!(!plausible_bounds(ScreenRect { x: 0.0, y: 0.0, ..CHAR }, true), "the screen corner");
        assert!(plausible_bounds(ScreenRect { x: 0.0, ..CHAR }, true), "the left screen edge is a real place");
        assert!(!plausible_bounds(ScreenRect { height: 0.0, ..CHAR }, true));
        assert!(!plausible_bounds(ScreenRect { height: 400.0, ..CHAR }, true));
        assert!(!plausible_bounds(ScreenRect { x: f64::NAN, ..CHAR }, true));
        assert!(!plausible_bounds(ScreenRect { width: f64::INFINITY, ..CHAR }, false));
        assert!(!plausible_bounds(ScreenRect { width: 100.5, ..CHAR }, true), "wider than one character");
        assert!(plausible_bounds(ScreenRect { width: 100.5, ..CHAR }, false));
    }

    /// What a made-up app answers, and what it was asked.
    #[derive(Default)]
    struct Answers {
        ranges: Vec<((usize, usize), ScreenRect)>,
        line: Option<ScreenRect>,
        marker: Option<ScreenRect>,
        previous_marker: Option<ScreenRect>,
        field: Option<ScreenRect>,
        asked: Vec<(usize, usize)>,
        asked_markers: Vec<&'static str>,
    }

    impl CaretLookups for Answers {
        fn range_bounds(&mut self, location: usize, length: usize) -> Option<ScreenRect> {
            self.asked.push((location, length));
            self.ranges.iter().find(|(range, _)| *range == (location, length)).map(|(_, rect)| *rect)
        }
        fn line_bounds(&mut self) -> Option<ScreenRect> {
            self.asked_markers.push("line");
            self.line
        }
        fn marker_bounds(&mut self) -> Option<ScreenRect> {
            self.asked_markers.push("marker");
            self.marker
        }
        fn previous_marker_bounds(&mut self) -> Option<ScreenRect> {
            self.asked_markers.push("previous-marker");
            self.previous_marker
        }
        fn field_frame(&mut self) -> Option<ScreenRect> {
            self.field
        }
    }

    /// Answers `caret_from_bounds` from a list of ((location, length), box)
    /// and records what was asked.
    fn caret(
        before: Option<char>,
        after: Option<char>,
        location: usize,
        known: &[((usize, usize), ScreenRect)],
    ) -> (Option<ScreenRect>, Vec<(usize, usize)>) {
        let mut answers = Answers { ranges: known.to_vec(), ..Default::default() };
        let found = caret_from_bounds(before, after, location, &mut answers);
        (found.map(|(rect, _)| rect), answers.asked)
    }

    #[test]
    fn the_cursor_is_the_trailing_edge_of_the_character_before_it() {
        let after_char = ScreenRect { x: 300.0, ..CHAR };
        let (found, asked) = caret(Some('a'), Some('b'), 5, &[((4, 1), CHAR), ((5, 1), after_char), ((5, 0), after_char)]);
        assert_eq!(found, Some(ScreenRect { x: 108.0, width: 0.0, ..CHAR }));
        assert_eq!(asked, [(4, 1), (5, 1)], "both sides are asked, so a line wrap between them is seen");
    }

    #[test]
    fn after_a_space_the_cursor_is_the_leading_edge_of_the_next_character() {
        let after_char = ScreenRect { x: 116.0, ..CHAR };
        let (found, _) = caret(Some(' '), Some('b'), 5, &[((4, 1), CHAR), ((5, 1), after_char)]);
        assert_eq!(found, Some(ScreenRect { width: 0.0, ..after_char }));
        let (found, _) = caret(Some(' '), None, 5, &[((4, 1), CHAR)]);
        assert_eq!(found, Some(ScreenRect { x: 108.0, width: 0.0, ..CHAR }), "at the end of the text the space is all there is");
    }

    #[test]
    fn at_a_line_wrap_the_cursor_is_on_the_line_the_app_names() {
        let next_line = ScreenRect { x: 20.0, y: 70.0, ..CHAR };
        let ranges = vec![((4, 1), CHAR), ((5, 1), next_line)];
        let line = |y| Some(ScreenRect { x: 20.0, y, width: 300.0, height: 18.0 });

        let mut lower = Answers { ranges: ranges.clone(), line: line(70.0), ..Default::default() };
        assert_eq!(caret_from_bounds(Some('a'), Some('b'), 5, &mut lower), Some((ScreenRect { width: 0.0, ..next_line }, "after")));
        assert_eq!(lower.asked_markers, ["line"]);

        let mut upper = Answers { ranges: ranges.clone(), line: line(50.0), ..Default::default() };
        assert_eq!(caret_from_bounds(Some(' '), Some('b'), 5, &mut upper), Some((ScreenRect { x: 108.0, width: 0.0, ..CHAR }, "before")));

        let mut unknown = Answers { ranges: ranges.clone(), ..Default::default() };
        assert_eq!(caret_from_bounds(Some('a'), Some('b'), 5, &mut unknown).map(|found| found.1), Some("before"));
        let mut made_up = Answers { ranges, line: Some(ScreenRect { x: 0.0, y: 0.0, ..CHAR }), ..Default::default() };
        assert_eq!(caret_from_bounds(Some('a'), Some('b'), 5, &mut made_up).map(|found| found.1), Some("before"));
    }

    #[test]
    fn the_line_is_not_asked_for_while_both_sides_are_on_one_line() {
        let after_char = ScreenRect { x: 108.0, y: 52.0, ..CHAR };
        let mut answers = Answers { ranges: vec![((4, 1), CHAR), ((5, 1), after_char)], ..Default::default() };
        assert_eq!(caret_from_bounds(Some('a'), Some('b'), 5, &mut answers).map(|found| found.1), Some("before"));
        assert!(answers.asked_markers.is_empty());
    }

    #[test]
    fn text_markers_are_asked_when_no_character_has_a_box() {
        let thin = ScreenRect { width: 0.0, ..CHAR };
        let mut answers = Answers { ranges: vec![((5, 0), CHAR)], marker: Some(thin), ..Default::default() };
        assert_eq!(caret_from_bounds(Some('a'), Some('b'), 5, &mut answers), Some((thin, "marker")));
        assert_eq!(answers.asked, [(4, 1), (5, 1)], "the empty range is not asked once the marker answers");

        let flat = ScreenRect { height: 0.0, ..thin };
        let mut answers = Answers { ranges: vec![((5, 0), CHAR)], marker: Some(flat), ..Default::default() };
        assert_eq!(caret_from_bounds(Some('a'), None, 5, &mut answers), Some((thin, "empty-range")));
    }

    #[test]
    fn the_marker_before_the_cursor_is_the_last_thing_asked() {
        let mut answers = Answers { previous_marker: Some(CHAR), ..Default::default() };
        assert_eq!(
            caret_from_bounds(Some('a'), None, 5, &mut answers),
            Some((ScreenRect { x: 108.0, width: 0.0, ..CHAR }, "previous-marker"))
        );
        assert_eq!(answers.asked, [(4, 1), (5, 0)]);
        assert_eq!(answers.asked_markers, ["marker", "previous-marker"]);

        let whole_line = ScreenRect { width: 600.0, ..CHAR };
        let mut answers = Answers { previous_marker: Some(whole_line), ..Default::default() };
        assert_eq!(caret_from_bounds(Some('a'), None, 5, &mut answers), None);

        // The line break's own box is on the line above the cursor.
        let mut answers = Answers { previous_marker: Some(CHAR), ..Default::default() };
        assert_eq!(caret_from_bounds(Some('\n'), None, 5, &mut answers), None);
        assert_eq!(answers.asked_markers, ["marker"]);
    }

    #[test]
    fn each_step_names_itself() {
        let mut answers = Answers { ranges: vec![((4, 1), CHAR)], ..Default::default() };
        assert_eq!(caret_from_bounds(Some('a'), None, 5, &mut answers).map(|found| found.1), Some("before"));
        let mut answers = Answers { ranges: vec![((5, 1), CHAR)], ..Default::default() };
        assert_eq!(caret_from_bounds(Some('a'), Some('b'), 5, &mut answers).map(|found| found.1), Some("after"));
    }

    #[test]
    fn a_character_of_two_units_is_asked_for_whole() {
        let (found, asked) = caret(Some('\u{1F600}'), None, 6, &[((4, 2), CHAR)]);
        assert_eq!(found, Some(ScreenRect { x: 108.0, width: 0.0, ..CHAR }));
        assert_eq!(asked, [(4, 2)]);
    }

    #[test]
    fn after_a_line_break_the_cursor_comes_from_the_character_after_it() {
        // The line break's own box is on the line above the cursor.
        let next_line = ScreenRect { x: 20.0, y: 70.0, ..CHAR };
        let (found, asked) = caret(Some('\n'), Some('b'), 5, &[((4, 1), CHAR), ((5, 1), next_line)]);
        assert_eq!(found, Some(ScreenRect { width: 0.0, ..next_line }));
        assert_eq!(asked, [(5, 1)]);
    }

    #[test]
    fn the_whole_field_is_not_taken_for_the_cursor() {
        let field = ScreenRect { x: 32.0, y: 104.0, width: 496.0, height: 40.0 };
        let mut answers = Answers { marker: Some(field), ..Default::default() };
        assert_eq!(caret_from_bounds(Some('a'), None, 5, &mut answers), None);
        let mut answers = Answers { ranges: vec![((5, 0), field)], ..Default::default() };
        assert_eq!(caret_from_bounds(Some('a'), None, 5, &mut answers), None);
        // A field taller than it is wide is told from a cursor by the field's own box.
        let tall = ScreenRect { x: 32.0, y: 104.0, width: 300.0, height: 320.0 };
        let mut answers = Answers { marker: Some(tall), field: Some(tall), ..Default::default() };
        assert_eq!(caret_from_bounds(Some('a'), None, 5, &mut answers), None);
        let narrow = ScreenRect { width: 80.0, ..field };
        let mut answers = Answers {
            field: Some(narrow),
            ranges: vec![((4, 1), narrow)],
            previous_marker: Some(narrow),
            ..Default::default()
        };
        assert_eq!(caret_from_bounds(Some('a'), None, 5, &mut answers), None);
        let thin = ScreenRect { x: 90.0, y: 110.0, width: 2.0, height: 18.0 };
        let mut answers = Answers { marker: Some(thin), field: Some(tall), ..Default::default() };
        assert_eq!(caret_from_bounds(Some('a'), None, 5, &mut answers).map(|found| found.1), Some("marker"));
    }

    struct Pieces {
        /// In reading order, each with the x of its first character.
        pieces: Vec<(Piece, f64, f64)>,
        asked: usize,
        /// How many pieces, counted from the last, can be read.
        readable: usize,
        field_marker: bool,
    }

    /// Text pieces whose characters are 10 wide and 18 tall.
    fn pieces(list: &[(Piece, f64, f64)]) -> Pieces {
        Pieces { pieces: list.to_vec(), asked: 0, readable: usize::MAX, field_marker: false }
    }

    fn text(text: &str, x: f64, y: f64) -> (Piece, f64, f64) {
        (Piece::Text(text.to_string()), x, y)
    }

    impl PieceLookups for Pieces {
        fn field_marker(&self) -> bool {
            self.field_marker
        }

        fn piece_from_last(&mut self, n: usize) -> Result<Option<Piece>, Unread> {
            self.asked += 1;
            if n >= self.readable {
                return Err(Unread);
            }
            Ok(self.pieces.len().checked_sub(n + 1).map(|at| self.pieces[at].0.clone()))
        }
        fn piece_range_bounds(&mut self, n: usize, location: usize, length: usize) -> Option<ScreenRect> {
            let (_, x, y) = self.pieces[self.pieces.len() - n - 1];
            Some(ScreenRect { x: x + location as f64 * 10.0, y, width: length as f64 * 10.0, height: 18.0 })
        }
    }

    fn at(x: f64, y: f64) -> Option<(ScreenRect, &'static str)> {
        Some((ScreenRect { x, y, width: 0.0, height: 18.0 }, "text-piece"))
    }

    #[test]
    fn the_cursor_at_the_end_is_after_the_last_piece_of_text() {
        let mut two = pieces(&[text("first line", 40.0, 100.0), text("second", 40.0, 122.0)]);
        assert_eq!(caret_from_pieces("first line\nsecond", "", &mut two), at(100.0, 122.0));
        assert_eq!(two.asked, 1, "only the last piece is read");
    }

    #[test]
    fn the_cursor_inside_the_text_is_found_by_matching_what_follows_it() {
        let mut two = pieces(&[text("first line", 40.0, 100.0), text("second", 40.0, 122.0)]);
        assert_eq!(caret_from_pieces("first", " line\nsecond", &mut two), at(90.0, 100.0));
        let mut styled = pieces(&[text("so ", 40.0, 100.0), text("bold", 70.0, 100.0), text(" end", 110.0, 100.0)]);
        assert_eq!(caret_from_pieces("so bo", "ld end", &mut styled), at(90.0, 100.0));
    }

    #[test]
    fn a_space_drawn_as_a_no_break_space_still_matches() {
        let mut one = pieces(&[text("hello\u{A0}", 40.0, 100.0)]);
        assert_eq!(caret_from_pieces("hello ", "", &mut one), at(100.0, 100.0));
    }

    #[test]
    fn the_cursor_at_the_start_of_a_line_is_before_its_first_character() {
        let mut two = pieces(&[text("first", 40.0, 100.0), text("second", 40.0, 122.0)]);
        assert_eq!(caret_from_pieces("first\n", "second", &mut two), at(40.0, 122.0));
        let mut one = pieces(&[text("only", 40.0, 100.0)]);
        assert_eq!(caret_from_pieces("", "only", &mut one), at(40.0, 100.0));
    }

    #[test]
    fn the_cursor_on_an_empty_last_line_is_at_that_lines_start() {
        let line = ScreenRect { x: 45.0, y: 135.0, width: 470.0, height: 22.0 };
        let mut list = pieces(&[text("first line", 45.0, 115.0), (Piece::EmptyLine(line), 0.0, 0.0)]);
        assert_eq!(
            caret_from_pieces("first line\n", "", &mut list),
            Some((ScreenRect { width: 0.0, ..line }, "empty-line"))
        );
        // The cursor at the end of the line above is not on the empty line.
        assert_eq!(caret_from_pieces("first line", "\n", &mut list), at(145.0, 115.0));
    }

    #[test]
    fn the_cursor_after_a_picture_is_at_the_pictures_end() {
        let picture = ScreenRect { x: 79.0, y: 113.0, width: 57.0, height: 22.0 };
        let mut list = pieces(&[text("hello ", 45.0, 115.0), (Piece::Object(picture), 0.0, 0.0)]);
        assert_eq!(
            caret_from_pieces("hello \u{FFFC}", "\n", &mut list),
            Some((ScreenRect { x: 136.0, width: 0.0, ..picture }, "text-piece"))
        );
        // Text that does not say the picture is there cannot place the cursor beside it.
        assert_eq!(caret_from_pieces("hello ", "\n", &mut list), None);
    }

    #[test]
    fn a_field_marker_distinguishes_a_trailing_picture_from_a_line_break() {
        let picture = ScreenRect { x: 79.0, y: 113.0, width: 57.0, height: 22.0 };
        let mut list = pieces(&[text("hello ", 45.0, 115.0), (Piece::Object(picture), 0.0, 0.0)]);
        assert_eq!(caret_from_pieces("hello ", "\n", &mut list), None);
        list.field_marker = true;
        assert_eq!(
            caret_from_pieces("hello ", "\n", &mut list),
            Some((ScreenRect { x: 136.0, width: 0.0, ..picture }, "text-piece"))
        );
    }

    #[test]
    fn a_single_blank_paragraph_can_supply_its_own_line_break() {
        let line = ScreenRect { x: 45.0, y: 113.0, width: 470.0, height: 22.0 };
        let mut list = pieces(&[(Piece::EmptyLine(line), 0.0, 0.0)]);
        assert_eq!(caret_from_pieces("\n", "", &mut list), Some((ScreenRect { width: 0.0, ..line }, "empty-line")));
    }

    #[test]
    fn a_picture_after_the_cursor_is_not_taken_for_the_place_of_the_cursor() {
        let picture = ScreenRect { x: 60.0, y: 98.0, width: 57.0, height: 22.0 };
        let mut list =
            pieces(&[text("ab", 40.0, 100.0), (Piece::Object(picture), 0.0, 0.0), text("cd", 117.0, 100.0)]);
        assert_eq!(caret_from_pieces("ab", "\u{FFFC}cd", &mut list), at(60.0, 100.0));
        assert_eq!(
            caret_from_pieces("ab\n", "\u{FFFC}cd", &mut list),
            Some((ScreenRect { width: 0.0, ..picture }, "text-piece")),
            "at the start of a line that begins with a picture"
        );
        assert_eq!(caret_from_pieces("ab", "cd", &mut list), None, "the text has no picture");
    }

    #[test]
    fn the_cursor_on_an_empty_line_between_others_is_on_that_line() {
        let line = |y| ScreenRect { x: 45.0, y, width: 470.0, height: 22.0 };
        let empty = |y| (Piece::EmptyLine(line(y)), 0.0, 0.0);
        let on = |y| Some((ScreenRect { width: 0.0, ..line(y) }, "empty-line"));
        let mut one = pieces(&[text("a", 45.0, 100.0), empty(122.0), text("b", 45.0, 144.0)]);
        assert_eq!(caret_from_pieces("a\n", "\nb", &mut one), on(122.0));
        let mut two = pieces(&[text("a", 45.0, 100.0), empty(122.0), empty(144.0), text("b", 45.0, 166.0)]);
        assert_eq!(caret_from_pieces("a\n", "\n\nb", &mut two), on(122.0));
        assert_eq!(caret_from_pieces("a\n\n", "\nb", &mut two), on(144.0));
        let mut ends = pieces(&[empty(100.0), text("a", 45.0, 122.0), empty(144.0), empty(166.0)]);
        assert_eq!(caret_from_pieces("", "\na\n\n", &mut ends), on(100.0));
        assert_eq!(caret_from_pieces("\na\n", "\n", &mut ends), on(144.0));
        assert_eq!(caret_from_pieces("\na\n\n", "", &mut ends), on(166.0));
    }

    #[test]
    fn empty_lines_that_do_not_add_up_to_the_text_give_no_cursor() {
        let line = ScreenRect { x: 45.0, y: 122.0, width: 470.0, height: 22.0 };
        let empty = (Piece::EmptyLine(line), 0.0, 0.0);
        let mut one = pieces(&[text("a", 45.0, 100.0), empty.clone(), text("b", 45.0, 144.0)]);
        assert_eq!(caret_from_pieces("a\n", "\n\nb", &mut one), None, "the text has two empty lines");
        let mut none = pieces(&[text("a", 45.0, 100.0), text("b", 45.0, 122.0)]);
        assert_eq!(caret_from_pieces("a\n", "\nb", &mut none), None, "no empty line is drawn");
        let mut two = pieces(&[text("a", 45.0, 100.0), empty.clone(), empty]);
        assert_eq!(caret_from_pieces("a\n", "", &mut two), None, "one more is drawn than the text has");
    }

    #[test]
    fn a_piece_that_cannot_be_read_gives_no_cursor() {
        let mut list = pieces(&[text("first", 40.0, 100.0), text("second", 40.0, 122.0)]);
        list.readable = 1;
        assert_eq!(caret_from_pieces("first", "\nsecond", &mut list), None);
        assert_eq!(caret_from_pieces("first\nsecond", "", &mut list), at(100.0, 122.0), "the last piece is enough");
        list.readable = 0;
        assert_eq!(caret_from_pieces("first\nsecond", "", &mut list), None);
    }

    #[test]
    fn the_text_before_the_cursor_must_match_its_piece_too() {
        let mut list = pieces(&[text("abcb", 40.0, 100.0)]);
        assert_eq!(caret_from_pieces("abcb", "", &mut list), at(80.0, 100.0));
        assert_eq!(caret_from_pieces("xyzb", "", &mut list), None);
    }

    /// A tree of (role, text, children) nodes named by their path from the field.
    struct Tree {
        nodes: Vec<(&'static str, &'static str, Vec<usize>)>,
        unreadable: Option<usize>,
        asks_left: usize,
    }

    impl PieceTree for Tree {
        type Node = usize;
        fn children(&mut self, node: &usize) -> Result<Vec<usize>, Unread> {
            if self.unreadable == Some(*node) { Err(Unread) } else { Ok(self.nodes[*node].2.clone()) }
        }
        fn role(&mut self, node: &usize) -> Result<String, Unread> {
            Ok(self.nodes[*node].0.to_string())
        }
        fn text(&mut self, node: &usize) -> Result<String, Unread> {
            Ok(self.nodes[*node].1.to_string())
        }
        fn frame(&mut self, node: &usize) -> Result<ScreenRect, Unread> {
            Ok(ScreenRect { x: 45.0, y: *node as f64 * 22.0, width: 470.0, height: 22.0 })
        }
        fn range_bounds(&mut self, node: &usize, location: usize, length: usize) -> Option<ScreenRect> {
            Some(ScreenRect { x: 45.0 + location as f64 * 10.0, y: *node as f64 * 22.0, width: length as f64 * 10.0, height: 18.0 })
        }
        fn in_time(&mut self) -> bool {
            self.asks_left = self.asks_left.saturating_sub(1);
            self.asks_left > 0
        }
    }

    /// A field (node 0) of three paragraphs: text with a bold part, an
    /// empty line, and text with a picture.
    fn tree() -> Tree {
        Tree {
            nodes: vec![
                ("AXTextArea", "", vec![1, 5, 6]),
                ("AXGroup", "", vec![2, 3]),
                ("AXStaticText", "so ", vec![]),
                ("AXGroup", "", vec![4]),
                ("AXStaticText", "bold", vec![]),
                ("AXGroup", "", vec![]),
                ("AXGroup", "", vec![7, 8]),
                ("AXStaticText", "hi ", vec![]),
                ("AXImage", "", vec![]),
            ],
            unreadable: None,
            asks_left: usize::MAX,
        }
    }

    fn read_all(mut pieces: TreePieces<Tree>) -> Result<Vec<Piece>, Unread> {
        let mut all = Vec::new();
        while let Some(piece) = pieces.piece_from_last(all.len())? {
            all.push(piece);
        }
        Ok(all)
    }

    #[test]
    fn the_leaves_under_a_field_are_read_from_the_last_as_text_empty_lines_and_objects() {
        let row = |node: f64| ScreenRect { x: 45.0, y: node * 22.0, width: 470.0, height: 22.0 };
        assert_eq!(
            read_all(TreePieces::under(tree(), &0).unwrap()),
            Ok(vec![
                Piece::Object(row(8.0)),
                Piece::Text("hi ".to_string()),
                Piece::EmptyLine(row(5.0)),
                Piece::Text("bold".to_string()),
                Piece::Text("so ".to_string()),
            ])
        );
        let mut pieces = TreePieces::under(tree(), &0).unwrap();
        assert_eq!(
            caret_from_pieces("so bold\n\nhi \u{FFFC}", "", &mut pieces),
            Some((ScreenRect { x: 515.0, width: 0.0, ..row(8.0) }, "text-piece"))
        );
        let mut pieces = TreePieces::under(tree(), &0).unwrap();
        assert_eq!(
            caret_from_pieces("so bo", "ld\n\nhi \u{FFFC}", &mut pieces),
            Some((ScreenRect { x: 65.0, y: 88.0, width: 0.0, height: 18.0 }, "text-piece"))
        );
    }

    #[test]
    fn an_element_that_cannot_be_read_ends_the_reading() {
        let unreadable = |node| Tree { unreadable: Some(node), ..tree() };
        assert!(TreePieces::under(unreadable(0), &0).is_err());
        assert_eq!(read_all(TreePieces::under(unreadable(3), &0).unwrap()), Err(Unread));
        let mut pieces = TreePieces::under(unreadable(3), &0).unwrap();
        assert_eq!(caret_from_pieces("so bo", "ld\n\nhi \u{FFFC}", &mut pieces), None);
    }

    #[test]
    fn the_reading_stops_when_time_runs_out() {
        let short = Tree { asks_left: 3, ..tree() };
        assert_eq!(read_all(TreePieces::under(short, &0).unwrap()), Err(Unread));
        let mut pieces = TreePieces::under(Tree { asks_left: 3, ..tree() }, &0).unwrap();
        assert_eq!(pieces.piece_from_last(0), Ok(Some(Piece::Object(ScreenRect { x: 45.0, y: 176.0, width: 470.0, height: 22.0 }))));
        assert_eq!(pieces.piece_range_bounds(0, 0, 1), None, "no box is asked for after the time is up");
    }

    #[test]
    fn a_tree_too_deep_or_too_large_ends_the_reading() {
        let mut deep = Tree { nodes: vec![("AXTextArea", "", vec![1])], unreadable: None, asks_left: usize::MAX };
        for node in 1..=DEEPEST_PIECE + 1 {
            deep.nodes.push(("AXGroup", "", vec![node + 1]));
        }
        deep.nodes.push(("AXStaticText", "deep", vec![]));
        assert_eq!(read_all(TreePieces::under(deep, &0).unwrap()), Err(Unread));
        let mut wide = Tree { nodes: vec![("AXTextArea", "", (1..=MOST_ELEMENTS + 1).collect())], unreadable: None, asks_left: usize::MAX };
        wide.nodes.extend((0..=MOST_ELEMENTS).map(|_| ("AXStaticText", "", vec![])));
        let mut pieces = TreePieces::under(wide, &0).unwrap();
        let read = (0..=MOST_ELEMENTS).map(|n| pieces.piece_from_last(n)).collect::<Vec<_>>();
        assert!(read[..MOST_ELEMENTS].iter().all(|piece| matches!(piece, Ok(Some(_)))));
        assert_eq!(read[MOST_ELEMENTS], Err(Unread));
    }

    #[test]
    fn pieces_that_do_not_match_the_text_give_no_cursor() {
        let mut other = pieces(&[text("something else", 40.0, 100.0)]);
        assert_eq!(caret_from_pieces("first", " line", &mut other), None);
        assert_eq!(caret_from_pieces("first", "", &mut other), None);
        assert_eq!(caret_from_pieces("first", "", &mut pieces(&[])), None);
    }

    #[test]
    fn the_search_stops_after_a_fixed_number_of_pieces() {
        let many: Vec<_> = (0..200).map(|_| text("a", 40.0, 100.0)).collect();
        let mut list = pieces(&many);
        assert_eq!(caret_from_pieces("", &"a".repeat(200), &mut list), None);
        assert_eq!(list.asked, MOST_PIECES);
    }

    #[test]
    fn the_cursor_is_placed_in_the_value_by_the_text_before_it() {
        // Counted without the paragraph break the value has.
        assert_eq!(cursor_in_value("one\ntwo", "onetwo"), Some(7));
        assert_eq!(cursor_in_value("one\ntwo", "onet"), Some(5));
        // Counted with it.
        assert_eq!(cursor_in_value("one\ntwo", "one\ntw"), Some(6));
        assert_eq!(cursor_in_value("one\n", "one"), Some(3));
        // A picture the value has and the count does not.
        assert_eq!(cursor_in_value("hi \u{FFFC} there", "hi  th"), Some(9));
        assert_eq!(cursor_in_value("", ""), Some(0));
        assert_eq!(cursor_in_value("one", "two"), None);
        assert_eq!(cursor_in_value("one", "ones"), None);
    }

    #[test]
    fn an_empty_range_is_the_last_thing_asked() {
        let (found, asked) = caret(Some('a'), Some('b'), 5, &[((5, 0), CHAR)]);
        assert_eq!(found, Some(ScreenRect { width: 0.0, ..CHAR }));
        assert_eq!(asked, [(4, 1), (5, 1), (5, 0)]);
        let (found, asked) = caret(None, None, 0, &[]);
        assert_eq!(found, None);
        assert_eq!(asked, [(0, 0)]);
    }

    #[test]
    fn an_implausible_answer_falls_through_to_the_next_question() {
        let whole_line = ScreenRect { width: 600.0, ..CHAR };
        let corner = ScreenRect { x: 0.0, y: 0.0, ..CHAR };
        let good = ScreenRect { x: 300.0, ..CHAR };
        let (found, _) = caret(Some('a'), Some('b'), 5, &[((4, 1), whole_line), ((5, 1), corner), ((5, 0), good)]);
        assert_eq!(found, Some(ScreenRect { width: 0.0, ..good }));
    }

    #[test]
    fn a_cursor_guessed_from_the_field_sits_at_its_leading_edge() {
        let one_line = ScreenRect { x: 200.0, y: 100.0, width: 400.0, height: 24.0 };
        assert_eq!(estimated_caret(one_line), ScreenRect { x: 204.0, y: 103.875, width: 0.0, height: 16.25 });
        let tall = ScreenRect { height: 300.0, ..one_line };
        assert_eq!(estimated_caret(tall), ScreenRect { x: 204.0, y: 104.0, width: 0.0, height: 16.25 });
        let short = ScreenRect { height: 30.0, ..one_line };
        assert_eq!(estimated_caret(short).y, 106.875, "centred while under two lines tall");
        let two_lines = ScreenRect { height: 32.5, ..one_line };
        assert_eq!(estimated_caret(two_lines).y, 108.125, "centred at exactly two lines tall");
        let over_two_lines = ScreenRect { height: 33.0, ..one_line };
        assert_eq!(estimated_caret(over_two_lines).y, 104.0);
        let tiny = ScreenRect { height: 10.0, ..one_line };
        assert_eq!(estimated_caret(tiny), ScreenRect { x: 204.0, y: 100.0, width: 0.0, height: 10.0 });
    }

    fn labels(role: &str, names: &[&str]) -> FieldLabels {
        FieldLabels { role: role.into(), names: names.iter().map(|name| name.to_string()).collect(), ..Default::default() }
    }

    #[test]
    fn a_search_field_is_told_from_its_subrole_or_its_labels() {
        let native = FieldLabels { subrole: "AXSearchField".into(), ..labels("AXTextField", &[]) };
        assert_eq!(purpose(&native), Purpose::Search);
        for name in ["Search", "Find in page", "find", "Quick search\u{2026}"] {
            assert_eq!(purpose(&labels("AXTextField", &[name])), Purpose::Search, "{name}");
            assert_eq!(purpose(&labels("AXComboBox", &["", name])), Purpose::Search, "{name}");
        }
    }

    #[test]
    fn a_label_that_only_contains_the_letters_is_not_a_search_field() {
        for name in ["Findings", "Research notes", "Title", ""] {
            assert_eq!(purpose(&labels("AXTextField", &[name])), Purpose::Prose, "{name}");
        }
    }

    #[test]
    fn a_text_area_is_for_prose_whatever_its_label_says() {
        assert_eq!(purpose(&labels("AXTextArea", &["Search or ask anything"])), Purpose::Prose);
    }

    #[test]
    fn a_browsers_own_one_line_field_is_its_address_bar() {
        let bar = FieldLabels { browser_control: true, ..labels("AXTextField", &["Search or enter address"]) };
        assert_eq!(purpose(&bar), Purpose::Address);
        let area = FieldLabels { browser_control: true, ..labels("AXTextArea", &[]) };
        assert_eq!(purpose(&area), Purpose::Prose);
    }

    #[test]
    fn a_field_that_reports_no_text_role_stays_unknown() {
        assert_eq!(purpose(&labels("AXGroup", &["Search"])), Purpose::Unknown);
        assert_eq!(purpose(&FieldLabels::default()), Purpose::Unknown);
    }

    #[test]
    fn only_text_fields_and_combo_boxes_hold_one_line() {
        assert!(is_one_line("AXTextField") && is_one_line("AXComboBox"));
        assert!(!is_one_line("AXTextArea") && !is_one_line("AXWebArea") && !is_one_line(""));
    }

    #[test]
    fn the_web_engine_is_told_from_the_bundled_framework_names() {
        assert_eq!(web_engine_of(["Electron Framework.framework", "Squirrel.framework"]), WebEngine::Electron);
        assert_eq!(web_engine_of(["Some Browser Framework.framework"]), WebEngine::Chromium);
        assert_eq!(web_engine_of(["Some Browser Framework.framework", "Electron Framework.framework"]), WebEngine::Electron);
        assert_eq!(web_engine_of(["Sparkle.framework", "Framework.framework", "Notes"]), WebEngine::Other);
        assert_eq!(web_engine_of(Vec::<String>::new()), WebEngine::Other);
    }

    #[test]
    fn the_web_engine_is_read_from_the_frameworks_folder_of_a_bundle() {
        let bundle = tempfile::tempdir().unwrap();
        assert_eq!(web_engine_at(bundle.path()), WebEngine::Other, "no Frameworks folder");
        let frameworks = bundle.path().join("Contents/Frameworks");
        std::fs::create_dir_all(frameworks.join("Electron Framework.framework")).unwrap();
        assert_eq!(web_engine_at(bundle.path()), WebEngine::Electron);
    }

    #[test]
    fn each_engine_is_asked_for_its_text_tree_its_own_way() {
        let ask = |manual, enhanced| TextTreeAsk { manual, enhanced };
        assert_eq!(text_tree_ask(WebEngine::Electron, "com.example.editor", false), ask(true, false));
        assert_eq!(text_tree_ask(WebEngine::Electron, "com.example.editor", true), ask(true, true));
        assert_eq!(text_tree_ask(WebEngine::Electron, "com.tinyspeck.slackmacgap", false), ask(true, true), "a listed app");
        assert_eq!(text_tree_ask(WebEngine::Chromium, "com.example.browser", false), ask(false, true));
        assert_eq!(text_tree_ask(WebEngine::Other, "com.example.notes", false), ask(false, false), "a native app is left alone");
        assert_eq!(text_tree_ask(WebEngine::Other, "com.example.notes", true), ask(false, true));
        assert_eq!(text_tree_ask(WebEngine::Other, "org.mozilla.firefox", false), ask(false, true));
        assert_eq!(text_tree_ask(WebEngine::Other, "com.apple.Safari", false), ask(false, false));
    }

    #[test]
    fn only_listed_apps_want_the_stronger_switch() {
        assert!(wants_enhanced("com.google.Chrome"));
        assert!(wants_enhanced("notion.id"));
        assert!(wants_enhanced("com.microsoft.Outlook"));
        assert!(!wants_enhanced("com.apple.Safari"));
        assert!(!wants_enhanced("com.google.chrome"), "the identifier is matched exactly");
        assert!(!wants_enhanced(""));
        assert_eq!(ENHANCED_APPS.len(), 18);
    }

    #[test]
    fn a_request_the_app_did_not_answer_is_tried_again_after_a_growing_wait() {
        let mut retry = TextTreeRetry::default();
        assert!(retry.start_try(1_000), "the first try");
        assert!(!retry.start_try(1_249));
        assert!(retry.start_try(1_250), "250 ms later");
        assert!(!retry.start_try(1_749));
        assert!(retry.start_try(1_750), "500 ms later");
        assert!(!retry.start_try(2_749));
        assert!(retry.start_try(2_750), "1 s later");
        assert!(!retry.start_try(4_749));
        assert!(retry.start_try(4_750), "2 s later");
        assert!(!retry.start_try(6_749), "the wait stops growing at 2 s");
        assert!(retry.start_try(6_750));
    }

    #[test]
    fn a_late_call_starts_its_wait_from_when_it_tried() {
        let mut retry = TextTreeRetry::default();
        assert!(retry.start_try(1_000));
        assert!(retry.start_try(3_000));
        assert!(!retry.start_try(3_499));
        assert!(retry.start_try(3_500));
    }

    #[test]
    fn the_request_is_given_up_ten_seconds_after_the_first_try() {
        let mut retry = TextTreeRetry::default();
        assert!(retry.start_try(1_000));
        assert!(retry.start_try(10_999));
        assert!(!retry.start_try(11_000));
        assert!(!retry.start_try(900_000));
    }

    #[test]
    fn a_request_that_went_through_is_not_made_again() {
        let mut retry = TextTreeRetry::default();
        assert!(retry.start_try(1_000));
        retry.finish();
        assert!(!retry.start_try(1_250));
        assert!(!retry.start_try(5_000));
    }
}

//! A text field: one line, or several that wrap and grow.
//!
//! Adapted from the text input example of the `gpui` library, Copyright Zed
//! Industries, Inc., licensed under the Apache License 2.0. Changed: colours
//! follow the window's theme, the owner hears about every change, and a
//! field made with [`TextField::multiline`] wraps, takes Shift+Enter as a new
//! line, and moves between lines with the arrow keys.

use crate::theme::Theme;
use gpui::{
    actions, div, fill, point, prelude::*, px, relative, size, App, AvailableSpace, Bounds, ClipboardItem,
    ContentMask, Context, CursorStyle, ElementId, ElementInputHandler, Entity, EntityInputHandler,
    EventEmitter, FocusHandle, Focusable, GlobalElementId, KeyBinding, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, Role, SharedString, Style,
    TextRun, TextStyle, UTF16Selection, UnderlineStyle, Window, WrappedLine,
};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

actions!(
    text_field,
    [
        Backspace, Delete, Left, Right, Up, Down, SelectLeft, SelectRight, SelectAll, Home, End,
        Newline, ShowCharacterPalette, Paste, Cut, Copy
    ]
);

const HEIGHT: Pixels = px(20.);
/// A field of several lines grows up to this many rows, then scrolls to
/// keep the cursor in view.
const MOST_ROWS: usize = 8;

pub fn keys() -> [KeyBinding; 16] {
    let field = Some("TextField");
    [
        KeyBinding::new("backspace", Backspace, field),
        KeyBinding::new("delete", Delete, field),
        KeyBinding::new("left", Left, field),
        KeyBinding::new("right", Right, field),
        KeyBinding::new("up", Up, field),
        KeyBinding::new("down", Down, field),
        KeyBinding::new("shift-enter", Newline, field),
        KeyBinding::new("shift-left", SelectLeft, field),
        KeyBinding::new("shift-right", SelectRight, field),
        KeyBinding::new("cmd-a", SelectAll, field),
        KeyBinding::new("cmd-v", Paste, field),
        KeyBinding::new("cmd-c", Copy, field),
        KeyBinding::new("cmd-x", Cut, field),
        KeyBinding::new("home", Home, field),
        KeyBinding::new("end", End, field),
        KeyBinding::new("ctrl-cmd-space", ShowCharacterPalette, field),
    ]
}

/// The text changed.
pub struct Changed;

impl EventEmitter<Changed> for TextField {}

pub struct TextField {
    focus_handle: FocusHandle,
    content: SharedString,
    placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_layout: Option<Layout>,
    last_bounds: Option<Bounds<Pixels>>,
    is_selecting: bool,
    /// Several lines: wraps, and takes Shift+Enter and the up and down keys.
    /// One line: those keys go on to whatever holds the field.
    multiline: bool,
    /// How far the text is scrolled up, once it is taller than the field.
    scrolled: Pixels,
}

/// The text as drawn: one wrapped line for each line of text, with the byte
/// where each starts.
struct Layout {
    text: SharedString,
    lines: Vec<(usize, WrappedLine)>,
    line_height: Pixels,
}

impl Layout {
    fn height(&self) -> Pixels {
        self.lines.iter().map(|(_, line)| line.size(self.line_height).height).sum::<Pixels>().max(self.line_height)
    }

    /// Where the byte `index` sits, from the top left of the text.
    fn position(&self, index: usize) -> Point<Pixels> {
        let mut top = Pixels::ZERO;
        for (start, line) in &self.lines {
            if index <= start + line.len() {
                let at = line
                    .position_for_index(index - start, self.line_height)
                    .unwrap_or_else(|| point(line.width(), Pixels::ZERO));
                return point(at.x, top + at.y);
            }
            top += line.size(self.line_height).height;
        }
        point(Pixels::ZERO, top)
    }

    /// The byte nearest `at`, a point from the top left of the text.
    fn index(&self, at: Point<Pixels>) -> usize {
        let mut top = Pixels::ZERO;
        let last = self.lines.len().saturating_sub(1);
        for (n, (start, line)) in self.lines.iter().enumerate() {
            let height = line.size(self.line_height).height;
            if at.y < top + height || n == last {
                let y = (at.y - top).max(Pixels::ZERO).min(height - px(1.));
                let inside = line
                    .closest_index_for_position(point(at.x.max(Pixels::ZERO), y), self.line_height)
                    .unwrap_or_else(|index| index);
                return start + inside.min(line.len());
            }
            top += height;
        }
        0
    }
}

impl TextField {
    pub fn new(placeholder: &'static str, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle().tab_stop(true),
            content: "".into(),
            placeholder: placeholder.into(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_layout: None,
            last_bounds: None,
            is_selecting: false,
            multiline: false,
            scrolled: Pixels::ZERO,
        }
    }

    /// A field of several lines that wraps and grows as text is added.
    pub fn multiline(placeholder: &'static str, cx: &mut Context<Self>) -> Self {
        Self { multiline: true, ..Self::new(placeholder, cx) }
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    /// Puts `text` in the field, with the cursor at its end.
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.content == text {
            return;
        }
        self.content = text.to_string().into();
        self.selected_range = text.len()..text.len();
        self.selection_reversed = false;
        self.marked_range = None;
        cx.emit(Changed);
        cx.notify();
    }

    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        self.replace_text_in_range(Some(0..self.offset_to_utf16(self.content.len())), "", window, cx);
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), window, cx);
        } else {
            self.move_to(self.selected_range.start, window, cx)
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), window, cx);
        } else {
            self.move_to(self.selected_range.end, window, cx)
        }
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
        self.select_to(self.content.len(), window, cx)
    }

    /// To the start of the cursor's line of text.
    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        let cursor = self.cursor_offset();
        self.move_to(self.content[..cursor].rfind('\n').map_or(0, |newline| newline + 1), window, cx);
    }

    /// To the end of the cursor's line of text.
    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        let cursor = self.cursor_offset();
        self.move_to(self.content[cursor..].find('\n').map_or(self.content.len(), |newline| cursor + newline), window, cx);
    }

    fn up(&mut self, _: &Up, window: &mut Window, cx: &mut Context<Self>) {
        self.move_row(-1., window, cx);
    }

    fn down(&mut self, _: &Down, window: &mut Window, cx: &mut Context<Self>) {
        self.move_row(1., window, cx);
    }

    /// Moves the cursor one row up (`-1`) or down (`1`), keeping its place
    /// across; past the first or last row it goes to the start or the end.
    fn move_row(&mut self, rows: f32, window: &mut Window, cx: &mut Context<Self>) {
        if !self.multiline {
            cx.propagate();
            return;
        }
        let Some(layout) = self.last_layout.as_ref().filter(|layout| layout.text == self.content) else {
            return;
        };
        let at = layout.position(self.cursor_offset());
        let y = at.y + layout.line_height * rows;
        let offset = if y < Pixels::ZERO {
            0
        } else if y >= layout.height() {
            self.content.len()
        } else {
            layout.index(point(at.x, y + layout.line_height / 2.))
        };
        self.move_to(offset, window, cx);
    }

    fn newline(&mut self, _: &Newline, window: &mut Window, cx: &mut Context<Self>) {
        if !self.multiline {
            cx.propagate();
            return;
        }
        self.replace_text_in_range(None, "\n", window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = self.previous_boundary(self.cursor_offset());
            if self.cursor_offset() == prev {
                window.play_system_bell();
                return;
            }
            self.select_to(prev, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.cursor_offset());
            if self.cursor_offset() == next {
                window.play_system_bell();
                return;
            }
            self.select_to(next, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.is_selecting = true;
        window.request_virtual_keyboard();

        if event.modifiers.shift {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        } else {
            self.move_to(self.index_for_mouse_position(event.position), window, cx)
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_selecting {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        }
    }

    fn show_character_palette(
        &mut self,
        _: &ShowCharacterPalette,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.show_character_palette();
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let text = if self.multiline { text } else { text.replace("\n", " ") };
            self.replace_text_in_range(None, &text, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }
    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.replace_text_in_range(None, "", window, cx)
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }

        // A layout from before the text changed points into other text: its
        // offsets could pass the end or split a character.
        let (Some(bounds), Some(layout)) =
            (self.last_bounds.as_ref(), self.last_layout.as_ref().filter(|layout| layout.text == self.content))
        else {
            return self.content.len();
        };
        if position.y < bounds.top() {
            return 0;
        }
        if position.y > bounds.bottom() {
            return self.content.len();
        }
        layout.index(point(position.x - bounds.left(), position.y - bounds.top() + self.scrolled))
    }

    /// Shapes the text, or the placeholder when there is none, in the
    /// field's own text `style`, wrapped to `width` when the field has
    /// several lines.
    fn layout(&self, style: &TextStyle, width: Option<Pixels>, window: &mut Window) -> Layout {
        let (text, color) = if self.content.is_empty() {
            (self.placeholder.clone(), Theme::of(window).muted)
        } else {
            (self.content.clone(), style.color)
        };
        let run = TextRun {
            len: text.len(),
            font: style.font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = if let Some(marked_range) = self.marked_range.as_ref() {
            vec![
                TextRun {
                    len: marked_range.start,
                    ..run.clone()
                },
                TextRun {
                    len: marked_range.end - marked_range.start,
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.0),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: text.len() - marked_range.end,
                    ..run
                },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect()
        } else {
            vec![run]
        };
        let font_size = style.font_size.to_pixels(window.rem_size());
        let wrap = width.filter(|_| self.multiline);
        let shaped = window.text_system().shape_text(text.clone(), font_size, &runs, wrap, None).unwrap_or_default();
        let mut start = 0;
        let lines = shaped
            .into_iter()
            .map(|line| {
                let at = start;
                start += line.len() + 1;
                (at, line)
            })
            .collect();
        let line_height = style.line_height_in_pixels(window.rem_size());
        Layout { text, lines, line_height }
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        };
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;

        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }

        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;

        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }

        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }
}

impl EntityInputHandler for TextField {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        // Every way text arrives (keys, paste, the input method) comes
        // through here, so a one-line field drops line breaks here.
        let flat;
        let new_text = if self.multiline {
            new_text
        } else {
            flat = new_text.replace(['\n', '\r'], "");
            flat.as_str()
        };

        self.content =
            (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..])
                .into();
        self.selected_range = range.start + new_text.len()..range.start + new_text.len();
        self.selection_reversed = false;
        self.marked_range.take();
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(Changed);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        self.content =
            (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..])
                .into();
        if !new_text.is_empty() {
            self.marked_range = Some(range.start..range.start + new_text.len());
        } else {
            self.marked_range = None;
        }
        let insertion_start_utf16 = self.offset_to_utf16(range.start);
        let inserted_length_utf16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|selected| {
                self.range_from_utf16(
                    &(insertion_start_utf16 + selected.start.min(inserted_length_utf16)
                        ..insertion_start_utf16 + selected.end.min(inserted_length_utf16)),
                )
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        self.selection_reversed = false;

        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let last_layout = self.last_layout.as_ref()?;
        if last_layout.text != self.content {
            return None;
        }
        let range = self.range_from_utf16(&range_utf16);
        let start = last_layout.position(range.start);
        let end = last_layout.position(range.end);
        let right = if end.y == start.y { end.x } else { bounds.size.width };
        let top = bounds.top() - self.scrolled + start.y;
        Some(Bounds::from_corners(
            point(bounds.left() + start.x, top),
            point(bounds.left() + right, top + last_layout.line_height),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, bounds, window, cx)
            .into_iter()
            .collect()
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let line_point = self.last_bounds?.localize(&point)?;
        let last_layout = self.last_layout.as_ref()?;

        if last_layout.text != self.content {
            return None;
        }
        let utf8_index = last_layout.index(gpui::point(line_point.x, line_point.y + self.scrolled));
        Some(self.offset_to_utf16(utf8_index))
    }
}

struct TextElement {
    input: Entity<TextField>,
}

struct PrepaintState {
    layout: Option<Layout>,
    cursor: Option<PaintQuad>,
    selection: Vec<PaintQuad>,
    scrolled: Pixels,
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        if !self.input.read(cx).multiline {
            style.size.height = window.line_height().into();
            return (window.request_layout(style, [], cx), ());
        }
        // Measuring runs after this element's text style is gone, so it
        // keeps a copy.
        let (input, text_style) = (self.input.clone(), window.text_style());
        let id = window.request_measured_layout(style, move |known, available, window, cx| {
            let width = known.width.or(match available.width {
                AvailableSpace::Definite(width) => Some(width),
                _ => None,
            });
            let layout = input.read(cx).layout(&text_style, width, window);
            let most = layout.line_height * MOST_ROWS as f32;
            size(width.unwrap_or(Pixels::ZERO), layout.height().min(most))
        });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let layout = input.layout(&window.text_style(), Some(bounds.size.width), window);
        let selected = input.selected_range.clone();
        let line_height = layout.line_height;

        // Keep the cursor's row inside the field once the text is taller.
        let cursor_at = layout.position(input.cursor_offset());
        let most = (layout.height() - bounds.size.height).max(Pixels::ZERO);
        let scrolled = input
            .scrolled
            .min(cursor_at.y)
            .max(cursor_at.y + line_height - bounds.size.height)
            .max(Pixels::ZERO)
            .min(most);
        let top = bounds.top() - scrolled;
        let theme = Theme::of(window);

        if selected.is_empty() {
            let cursor = fill(
                Bounds::new(point(bounds.left() + cursor_at.x, top + cursor_at.y), size(px(2.), line_height)),
                theme.text,
            );
            return PrepaintState { layout: Some(layout), cursor: Some(cursor), selection: Vec::new(), scrolled };
        }
        // A selection is one band on a row, or the first row to the right
        // edge, any whole rows between, and the last row from the left edge.
        let start = layout.position(selected.start);
        let end = layout.position(selected.end);
        let band = |left: Pixels, right: Pixels, from: Pixels, to: Pixels| {
            fill(
                Bounds::from_corners(point(bounds.left() + left, top + from), point(bounds.left() + right, top + to)),
                theme.text.opacity(0.2),
            )
        };
        let selection = if start.y == end.y {
            vec![band(start.x, end.x, start.y, start.y + line_height)]
        } else {
            let mut bands = vec![band(start.x, bounds.size.width, start.y, start.y + line_height)];
            if end.y > start.y + line_height {
                bands.push(band(Pixels::ZERO, bounds.size.width, start.y + line_height, end.y));
            }
            bands.push(band(Pixels::ZERO, end.x, end.y, end.y + line_height));
            bands
        };
        PrepaintState { layout: Some(layout), cursor: None, selection, scrolled }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        let layout = prepaint.layout.take().unwrap();
        let scrolled = prepaint.scrolled;
        let selection = std::mem::take(&mut prepaint.selection);
        let cursor = prepaint.cursor.take().filter(|_| focus_handle.is_focused(window));
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for band in selection {
                window.paint_quad(band);
            }
            let mut top = bounds.top() - scrolled;
            for (_, line) in &layout.lines {
                line.paint(point(bounds.left(), top), layout.line_height, gpui::TextAlign::Left, None, window, cx)
                    .unwrap();
                top += line.size(layout.line_height).height;
            }
            if let Some(cursor) = cursor {
                window.paint_quad(cursor);
            }
        });

        self.input.update(cx, |input, _cx| {
            input.last_layout = Some(layout);
            input.last_bounds = Some(bounds);
            input.scrolled = scrolled;
        });
    }
}

impl Render for TextField {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let field = div()
            .id("text-field")
            .key_context("TextField")
            .track_focus(&self.focus_handle(cx))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::show_character_palette))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .role(if self.multiline { Role::MultilineTextInput } else { Role::SearchInput })
            .aria_label(self.placeholder.clone())
            .aria_value(self.content.clone())
            .w_full()
            .line_height(HEIGHT)
            .overflow_hidden();
        let field = if self.multiline { field } else { field.h(HEIGHT) };
        field.child(TextElement { input: cx.entity() })
    }
}

impl Focusable for TextField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sections::harness::Shown;
    use gpui::{actions, Keystroke};

    actions!(field_test, [ParentUp]);

    /// A field inside a holder that also listens for the up key, the way
    /// the timeline does around its search field.
    struct Holder {
        field: Entity<TextField>,
        parent_ups: usize,
    }

    impl Render for Holder {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .key_context("Holder")
                .on_action(cx.listener(|this, _: &ParentUp, _, _| this.parent_ups += 1))
                .w(px(240.))
                .child(self.field.clone())
        }
    }

    fn open(multiline: bool) -> Shown<Holder> {
        let mut shown = Shown::new(move |window, cx| {
            let field = cx.new(|cx| if multiline { TextField::multiline("Type", cx) } else { TextField::new("Type", cx) });
            window.focus(&field.read(cx).focus_handle(cx), cx);
            Holder { field, parent_ups: 0 }
        });
        shown.cx.update(|cx| {
            cx.bind_keys(keys());
            cx.bind_keys([KeyBinding::new("up", ParentUp, Some("Holder"))]);
        });
        shown
    }

    impl Shown<Holder> {
        fn press(&mut self, keys: &'static str) {
            for key in keys.split(' ') {
                self.draw("text-field");
                let key = Keystroke::parse(key).unwrap();
                self.cx.update_window(self.window.into(), move |_, window, cx| window.dispatch_keystroke(key, cx)).unwrap();
                self.cx.run_until_parked();
            }
        }

        fn set(&mut self, text: &'static str) {
            self.act(|this, _, cx| this.field.update(cx, |field, cx| field.set_text(text, cx)));
        }

        fn text(&mut self) -> String {
            self.act(|this, _, cx| this.field.read(cx).text().to_string())
        }

        fn cursor(&mut self) -> usize {
            self.act(|this, _, cx| this.field.read(cx).cursor_offset())
        }

        fn height(&mut self) -> Pixels {
            self.draw("text-field");
            self.act(|this, _, cx| this.field.read(cx).last_bounds.unwrap().size.height)
        }

        fn paste(&mut self, text: &'static str) {
            self.cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(text.into())));
            self.press("cmd-v");
        }
    }

    #[test]
    fn a_click_before_the_new_text_is_drawn_lands_inside_the_new_text() {
        let mut shown = open(false);
        shown.set("a much longer line of text");
        shown.draw("text-field");
        let index = shown.act(|this, _, cx| {
            this.field.update(cx, |field, cx| {
                field.set_text("é", cx);
                let bounds = field.last_bounds.unwrap();
                let index = field.index_for_mouse_position(point(bounds.right() - px(2.), bounds.center().y));
                assert!(field.content.is_char_boundary(index), "{index} splits a character");
                index
            })
        });
        assert!(index <= "é".len(), "{index} is past the end");
    }

    #[test]
    fn shift_enter_starts_a_new_line_in_a_field_of_several_lines() {
        let mut shown = open(true);
        shown.set("one");
        shown.press("shift-enter t w o");
        assert_eq!(shown.text(), "one\ntwo");
    }

    #[test]
    fn a_one_line_field_ignores_shift_enter_and_passes_up_on() {
        let mut shown = open(false);
        shown.set("one");
        shown.press("shift-enter up");
        assert_eq!(shown.text(), "one");
        assert_eq!(shown.act(|this, _, _| this.parent_ups), 1);
    }

    #[test]
    fn up_in_a_field_of_several_lines_stays_in_the_field() {
        let mut shown = open(true);
        shown.set("one\ntwo");
        shown.press("up");
        assert_eq!(shown.cursor(), 3, "the end of the first line");
        assert_eq!(shown.act(|this, _, _| this.parent_ups), 0);
        shown.press("up");
        assert_eq!(shown.cursor(), 0, "above the first row goes to the start");
        shown.press("down down");
        assert_eq!(shown.cursor(), 7, "below the last row goes to the end");
    }

    #[test]
    fn home_and_end_stay_on_the_cursors_line() {
        let mut shown = open(true);
        shown.set("one\ntwo\nsix");
        shown.press("up home");
        assert_eq!(shown.cursor(), 4);
        shown.press("end");
        assert_eq!(shown.cursor(), 7);
    }

    #[test]
    fn paste_keeps_new_lines_only_in_a_field_of_several_lines() {
        let mut several = open(true);
        several.paste("a\nb");
        assert_eq!(several.text(), "a\nb");
        let mut one = open(false);
        one.paste("a\nb");
        assert_eq!(one.text(), "a b");
    }

    #[test]
    fn a_field_of_several_lines_grows_then_stops_at_its_most_rows() {
        let mut shown = open(true);
        let one = shown.height();
        shown.set("1\n2\n3");
        assert_eq!(shown.height(), one * 3.);
        shown.set("1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12");
        assert_eq!(shown.height(), one * MOST_ROWS as f32);
        assert_eq!(shown.cursor(), shown.text().len(), "the cursor stays at the end");
        let scrolled = shown.act(|this, _, cx| this.field.read(cx).scrolled);
        assert_eq!(scrolled, one * 4., "scrolled so the last row shows");
    }
}

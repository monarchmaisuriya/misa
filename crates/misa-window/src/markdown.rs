//! Draws Markdown: chat answers and notes. Both pages call `markdown` so a
//! heading, a list or a piece of code looks the same in each, and no
//! Markdown marker (`**`, a leading `#`, a code fence) reaches the screen.

use std::ops::Range;

use gpui::{
    div, prelude::*, relative, AnyElement, Div, ElementId, Role, FontStyle, FontWeight, HighlightStyle, InteractiveText,
    SharedString, StrikethroughStyle, StyledText, UnderlineStyle,
};
use pulldown_cmark::{Alignment, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use crate::fonts::MONO;
use crate::theme::{Theme, Type};

/// How a piece of running text is set.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Look {
    strong: bool,
    emphasis: bool,
    code: bool,
    struck: bool,
    link: bool,
}

/// One line of running text: its words, and the looks and links over them.
#[derive(Default, Debug, PartialEq)]
pub struct Inline {
    pub text: String,
    looks: Vec<(Range<usize>, Look)>,
    links: Vec<(Range<usize>, String)>,
}

impl Inline {
    fn push(&mut self, words: &str, look: Look) {
        if words.is_empty() {
            return;
        }
        let start = self.text.len();
        self.text.push_str(words);
        match self.looks.last_mut() {
            Some((range, last)) if *last == look && range.end == start => range.end = self.text.len(),
            _ => self.looks.push((start..self.text.len(), look)),
        }
    }

    fn is_empty(&self) -> bool {
        self.text.trim().is_empty()
    }
}

/// A block of a Markdown text, in the order it is read.
#[derive(Debug, PartialEq)]
pub enum Block {
    Paragraph(Inline),
    Heading(u8, Inline),
    List { start: Option<u64>, items: Vec<Vec<Block>> },
    Code(String),
    Quote(Vec<Block>),
    Rule,
    /// `align` holds each column's alignment from the `---:` row.
    Table { align: Vec<Alignment>, head: Vec<Inline>, rows: Vec<Vec<Inline>> },
}

/// Reads Markdown into blocks. Raw HTML is kept as text, because notes and
/// answers are read, never run.
pub fn blocks(text: &str) -> Vec<Block> {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut reader = Reader::default();
    for event in Parser::new_ext(text, options) {
        reader.read(event);
    }
    reader.finish()
}

/// What the reader is inside of, outermost first.
enum Open {
    Quote(Vec<Block>),
    List { start: Option<u64>, items: Vec<Vec<Block>> },
    Item(Vec<Block>),
    Table { align: Vec<Alignment>, head: Vec<Inline>, rows: Vec<Vec<Inline>>, in_head: bool },
    Row(Vec<Inline>),
}

#[derive(Default)]
struct Reader {
    done: Vec<Block>,
    open: Vec<Open>,
    /// Running text being collected, with the heading level when it is one.
    line: Option<(Inline, Option<u8>)>,
    code: Option<String>,
    look: Look,
    link: Option<(usize, String)>,
}

impl Reader {
    fn read(&mut self, event: Event) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(words) => self.words(&words),
            Event::Code(words) => {
                let look = Look { code: true, ..self.look };
                self.line_mut().push(&words, look);
            }
            Event::Html(words) | Event::InlineHtml(words) => self.words(&words),
            Event::SoftBreak => self.words(" "),
            Event::HardBreak => self.words("\n"),
            Event::Rule => {
                self.close_line();
                self.place(Block::Rule);
            }
            Event::TaskListMarker(done) => self.words(if done { "☑ " } else { "☐ " }),
            Event::FootnoteReference(name) => self.words(&format!("[{name}]")),
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Paragraph => self.close_line(),
            Tag::Heading { level, .. } => {
                self.close_line();
                self.line = Some((Inline::default(), Some(heading_level(level))));
            }
            Tag::CodeBlock(_) => {
                self.close_line();
                self.code = Some(String::new());
            }
            Tag::BlockQuote(_) => {
                self.close_line();
                self.open.push(Open::Quote(Vec::new()));
            }
            Tag::List(start) => {
                self.close_line();
                self.open.push(Open::List { start, items: Vec::new() });
            }
            Tag::Item => {
                self.close_line();
                self.open.push(Open::Item(Vec::new()));
            }
            Tag::Table(align) => {
                self.close_line();
                self.open.push(Open::Table { align, head: Vec::new(), rows: Vec::new(), in_head: false });
            }
            Tag::TableHead => {
                if let Some(Open::Table { in_head, .. }) = self.open.last_mut() {
                    *in_head = true;
                }
                self.open.push(Open::Row(Vec::new()));
            }
            Tag::TableRow => self.open.push(Open::Row(Vec::new())),
            Tag::TableCell => self.line = Some((Inline::default(), None)),
            Tag::Emphasis => self.look.emphasis = true,
            Tag::Strong => self.look.strong = true,
            Tag::Strikethrough => self.look.struck = true,
            Tag::Link { dest_url, .. } => {
                self.look.link = true;
                let start = self.line_mut().text.len();
                self.link = Some((start, dest_url.to_string()));
            }
            Tag::Image { dest_url, .. } => self.words(&format!("[image: {dest_url}]")),
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::Heading(_) => self.close_line(),
            TagEnd::CodeBlock => {
                let code = self.code.take().unwrap_or_default();
                self.place(Block::Code(code.trim_end_matches('\n').to_string()));
            }
            TagEnd::BlockQuote(_) => {
                self.close_line();
                if let Some(Open::Quote(inside)) = self.open.pop() {
                    self.place(Block::Quote(inside));
                }
            }
            TagEnd::Item => {
                self.close_line();
                if let Some(Open::Item(inside)) = self.open.pop() {
                    if let Some(Open::List { items, .. }) = self.open.last_mut() {
                        items.push(inside);
                    }
                }
            }
            TagEnd::List(_) => {
                self.close_line();
                if let Some(Open::List { start, items }) = self.open.pop() {
                    self.place(Block::List { start, items });
                }
            }
            TagEnd::TableCell => {
                let cell = self.line.take().map(|(line, _)| line).unwrap_or_default();
                if let Some(Open::Row(cells)) = self.open.last_mut() {
                    cells.push(cell);
                }
            }
            TagEnd::TableHead | TagEnd::TableRow => {
                if let Some(Open::Row(cells)) = self.open.pop() {
                    if let Some(Open::Table { head, rows, in_head, .. }) = self.open.last_mut() {
                        if *in_head {
                            *head = cells;
                            *in_head = false;
                        } else {
                            rows.push(cells);
                        }
                    }
                }
            }
            TagEnd::Table => {
                if let Some(Open::Table { align, head, rows, .. }) = self.open.pop() {
                    self.place(Block::Table { align, head, rows });
                }
            }
            TagEnd::Emphasis => self.look.emphasis = false,
            TagEnd::Strong => self.look.strong = false,
            TagEnd::Strikethrough => self.look.struck = false,
            TagEnd::Link => {
                self.look.link = false;
                if let Some((start, url)) = self.link.take() {
                    let line = self.line_mut();
                    let end = line.text.len();
                    if end > start {
                        line.links.push((start..end, url));
                    }
                }
            }
            _ => {}
        }
    }

    fn words(&mut self, words: &str) {
        if let Some(code) = &mut self.code {
            code.push_str(words);
            return;
        }
        let look = self.look;
        self.line_mut().push(words, look);
    }

    fn line_mut(&mut self) -> &mut Inline {
        &mut self.line.get_or_insert_with(|| (Inline::default(), None)).0
    }

    /// Ends the running text, if any, as a paragraph or heading. A table
    /// cell keeps its own text until the cell ends.
    fn close_line(&mut self) {
        if matches!(self.open.last(), Some(Open::Row(_))) {
            return;
        }
        if let Some((line, level)) = self.line.take() {
            if !line.is_empty() {
                self.place(match level {
                    Some(level) => Block::Heading(level, line),
                    None => Block::Paragraph(line),
                });
            }
        }
    }

    fn place(&mut self, block: Block) {
        match self.open.last_mut() {
            Some(Open::Quote(inside)) | Some(Open::Item(inside)) => inside.push(block),
            // Text straight inside a list without an item: keep it as an item.
            Some(Open::List { items, .. }) => items.push(vec![block]),
            _ => self.done.push(block),
        }
    }

    fn finish(mut self) -> Vec<Block> {
        self.close_line();
        if let Some(code) = self.code.take() {
            self.place(Block::Code(code));
        }
        while let Some(open) = self.open.pop() {
            let block = match open {
                Open::Quote(inside) => Block::Quote(inside),
                Open::List { start, items } => Block::List { start, items },
                Open::Item(inside) => Block::List { start: None, items: vec![inside] },
                Open::Table { align, head, rows, .. } => Block::Table { align, head, rows },
                Open::Row(cells) => Block::Table { align: Vec::new(), head: cells, rows: Vec::new() },
            };
            self.place(block);
        }
        self.done
    }
}

fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// Draws a Markdown text as a column of blocks. `id` keeps the element ids
/// of two texts on one page apart.
/// The words of `text` without Markdown marks, one block per line, for
/// reading aloud. Code blocks are left out: read aloud they are noise.
pub fn spoken(text: &str) -> String {
    pieces(&blocks(text), false).join("\n")
}

/// Every piece of text a reader would see, in order.
fn pieces(blocks: &[Block], with_code: bool) -> Vec<String> {
    let mut out = Vec::new();
    for block in blocks {
        match block {
            Block::Paragraph(line) | Block::Heading(_, line) => out.push(line.text.clone()),
            Block::List { items, .. } => items.iter().for_each(|item| out.extend(pieces(item, with_code))),
            Block::Code(code) if with_code => out.push(code.clone()),
            Block::Code(_) | Block::Rule => {}
            Block::Quote(inside) => out.extend(pieces(inside, with_code)),
            Block::Table { head, rows, .. } => {
                out.extend(head.iter().map(|cell| cell.text.clone()));
                rows.iter().for_each(|row| out.extend(row.iter().map(|cell| cell.text.clone())));
            }
        }
    }
    out
}

pub fn markdown(id: impl Into<SharedString>, text: &str, theme: Theme) -> Div {
    let id: SharedString = id.into();
    let mut counter = 0;
    column(&id, &blocks(text), theme, &mut counter).line_height(relative(1.6))
}

fn column(id: &SharedString, blocks: &[Block], theme: Theme, counter: &mut usize) -> Div {
    div().flex().flex_col().gap_3().min_w_0().children(blocks.iter().map(|block| draw(id, block, theme, counter)))
}

fn draw(id: &SharedString, block: &Block, theme: Theme, counter: &mut usize) -> AnyElement {
    match block {
        Block::Paragraph(line) => div().text_color(theme.text).child(words(id, line, theme, counter)).into_any_element(),
        Block::Heading(level, line) => {
            *counter += 1;
            let heading = div().id(ElementId::Name(format!("{id}-heading-{counter}").into())).role(Role::Heading).aria_level(*level as usize).text_color(theme.text).pt_1();
            let heading = match level {
                1 => heading.title(),
                2 => heading.heading(),
                _ => heading.label(),
            };
            heading.child(words(id, line, theme, counter)).into_any_element()
        }
        Block::List { start, items } => div()
            .flex()
            .flex_col()
            .gap_1()
            .children(items.iter().enumerate().map(|(index, item)| {
                let marker = match start {
                    Some(first) => format!("{}.", first + index as u64),
                    None => "•".to_string(),
                };
                div()
                    .flex()
                    .gap_2()
                    .child(div().flex_none().min_w_4().text_color(theme.muted).child(marker))
                    .child(column(id, item, theme, counter).gap_1().flex_1())
            }))
            .into_any_element(),
        Block::Code(code) => div()
            .px_3()
            .py_2()
            .rounded_md()
            .bg(theme.hover)
            .text_color(theme.text)
            .code()
            .line_height(relative(1.5))
            .child(code.clone())
            .into_any_element(),
        Block::Quote(inside) => div()
            .pl_3()
            .border_l_2()
            .border_color(theme.line)
            .text_color(theme.muted)
            .child(column(id, inside, theme, counter))
            .into_any_element(),
        Block::Rule => div().h_px().bg(theme.line).into_any_element(),
        Block::Table { align, head, rows } => {
            let width = head.len().max(rows.iter().map(Vec::len).max().unwrap_or(0));
            let row = |cells: &[Inline], strong: bool, counter: &mut usize| {
                div()
                    .flex()
                    .gap_3()
                    .py_1p5()
                    .border_b_1()
                    .border_color(theme.line)
                    .children((0..width).map(|at| {
                        let cell = div().flex_1().min_w_0().text_color(if strong { theme.muted } else { theme.text });
                        let cell = if strong { cell.label() } else { cell };
                        let cell = match align.get(at) {
                            Some(Alignment::Right) => cell.text_right(),
                            Some(Alignment::Center) => cell.text_center(),
                            _ => cell,
                        };
                        match cells.get(at) {
                            Some(line) => cell.child(words(id, line, theme, counter)),
                            None => cell,
                        }
                    }))
            };
            let mut table = div().flex().flex_col();
            if !head.is_empty() {
                table = table.child(row(head, true, counter));
            }
            for cells in rows {
                table = table.child(row(cells, false, counter));
            }
            table.into_any_element()
        }
    }
}

/// Only web and mail links open; anything else (a file, an app's own link)
/// stays as text, because a note or an answer could hold any link.
fn opens(url: &str) -> bool {
    let url = url.trim().to_ascii_lowercase();
    url.starts_with("https://") || url.starts_with("http://") || url.starts_with("mailto:")
}

fn words(id: &SharedString, line: &Inline, theme: Theme, counter: &mut usize) -> AnyElement {
    let highlights: Vec<(Range<usize>, HighlightStyle)> = line
        .looks
        .iter()
        .filter(|(_, look)| *look != Look::default())
        .map(|(range, look)| {
            let mut style = HighlightStyle::default();
            if look.strong {
                style.font_weight = Some(FontWeight::SEMIBOLD);
            }
            if look.emphasis {
                style.font_style = Some(FontStyle::Italic);
            }
            if look.code {
                style.background_color = Some(theme.hover);
            }
            if look.struck {
                style.strikethrough = Some(StrikethroughStyle { thickness: gpui::px(1.), color: Some(theme.muted) });
            }
            if look.link {
                style.color = Some(theme.focus);
                style.underline = Some(UnderlineStyle { thickness: gpui::px(1.), color: Some(theme.focus), wavy: false });
            }
            (range.clone(), style)
        })
        .collect();
    let mono: Vec<(Range<usize>, SharedString)> =
        line.looks.iter().filter(|(_, look)| look.code).map(|(range, _)| (range.clone(), MONO.into())).collect();
    let text = StyledText::new(line.text.clone()).with_highlights(highlights).with_font_family_overrides(mono);
    let links: Vec<(Range<usize>, String)> = line.links.iter().filter(|(_, url)| opens(url)).cloned().collect();
    if links.is_empty() {
        return text.into_any_element();
    }
    *counter += 1;
    let element_id = ElementId::Name(format!("{id}-link-{counter}").into());
    let ranges = links.iter().map(|(range, _)| range.clone()).collect();
    let urls: Vec<String> = links.into_iter().map(|(_, url)| url).collect();
    InteractiveText::new(element_id, text)
        .on_click(ranges, move |index, _, cx| {
            if let Some(url) = urls.get(index) {
                cx.open_url(url);
            }
        })
        .into_any_element()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Every piece of text a reader would see, in order.
    fn shown(blocks: &[Block]) -> Vec<String> {
        pieces(blocks, true)
    }

    #[test]
    fn spoken_text_drops_the_marks_and_the_code() {
        let text = "## Plan\n\n- **one** item\n- see [the doc](https://example.com)\n\n```\nlet x = 1;\n```\n\nDone.";
        assert_eq!(spoken(text), "Plan\none item\nsee the doc\nDone.");
    }

    pub const LONG_NOTE: &str = "# Thursday\n\n## What you did\n\n- Reviewed the **release plan** for `misa-window` with the team.\n- Fixed the *keychain* prompt so it asks once.\n  - Checked it on a locked Mac.\n  - Wrote [the notes](https://example.com/notes).\n\n## Open\n\n1. Ship the new window.\n2. Fix the junk call lines.\n\n> Remember: the backup is in `~/.misa-backup`.\n\n```rust\nfn main() {\n    println!(\"hi\");\n}\n```\n\n| Call | Length |\n| --- | ---: |\n| Standup | 15 min |\n| Design | 1 h 20 min |\n\n---\n\nDone ~~today~~ tomorrow.";

    #[test]
    fn no_markdown_marker_reaches_the_screen() {
        let text = shown(&blocks(LONG_NOTE)).join("\n");
        for marker in ["**", "```", "~~", "](", "| ---"] {
            assert!(!text.contains(marker), "{marker:?} shown in {text}");
        }
        for line in text.lines() {
            assert!(!line.starts_with('#'), "heading marker shown: {line}");
            assert!(!line.starts_with("- "), "bullet marker shown: {line}");
            assert!(!line.starts_with("> "), "quote marker shown: {line}");
        }
        assert!(text.contains("release plan") && text.contains("misa-window") && text.contains("Standup"));
    }

    #[test]
    fn each_kind_of_block_is_read() {
        let read = blocks(LONG_NOTE);
        assert!(matches!(&read[0], Block::Heading(1, line) if line.text == "Thursday"));
        assert!(matches!(&read[1], Block::Heading(2, _)));
        let Block::List { start: None, items } = &read[2] else { panic!("bullets: {:?}", read[2]) };
        assert_eq!(items.len(), 2);
        assert!(matches!(&items[1][1], Block::List { items, .. } if items.len() == 2), "nested list kept");
        assert!(read.iter().any(|block| matches!(block, Block::List { start: Some(1), items } if items.len() == 2)));
        assert!(read.iter().any(|block| matches!(block, Block::Quote(_))));
        assert!(read.iter().any(|block| matches!(block, Block::Code(code) if code.starts_with("fn main()") && !code.ends_with('\n'))));
        assert!(read.iter().any(|block| matches!(
            block,
            Block::Table { align, head, rows }
                if head.len() == 2 && rows.len() == 2 && *align == [Alignment::None, Alignment::Right]
        )));
        assert!(read.iter().any(|block| matches!(block, Block::Rule)));
    }

    #[test]
    fn looks_and_links_cover_the_right_words() {
        let read = blocks("Use **bold**, *slant*, `code` and [a link](https://example.com).");
        let Block::Paragraph(line) = &read[0] else { panic!() };
        assert_eq!(line.text, "Use bold, slant, code and a link.");
        let covering = |words: &str| {
            let start = line.text.find(words).unwrap();
            line.looks.iter().find(|(range, _)| range.start == start && range.end == start + words.len()).map(|(_, look)| *look)
        };
        assert!(covering("bold").unwrap().strong);
        assert!(covering("slant").unwrap().emphasis);
        assert!(covering("code").unwrap().code);
        assert!(covering("a link").unwrap().link);
        assert_eq!(line.links, vec![(line.text.find("a link").unwrap()..line.text.find("a link").unwrap() + 6, "https://example.com".to_string())]);
    }

    #[test]
    fn only_web_and_mail_links_open() {
        assert!(opens("https://example.com") && opens("http://a.b") && opens("mailto:a@b.c"));
        assert!(!opens("file:///etc/passwd") && !opens("javascript:alert(1)") && !opens("misa://x"));
    }

    #[test]
    fn plain_text_stays_one_paragraph_per_block_and_lines_join() {
        let read = blocks("first line\nsecond line\n\nnew paragraph");
        assert_eq!(shown(&read), vec!["first line second line", "new paragraph"]);
        assert!(blocks("").is_empty());
        assert!(blocks("   \n\n").is_empty());
    }

    #[test]
    fn an_unfinished_answer_still_reads() {
        // Chat answers arrive a piece at a time: a fence or list may not be closed yet.
        let read = blocks("Here:\n\n```\nlet a = 1;\n");
        assert!(matches!(&read[1], Block::Code(code) if code.contains("let a = 1;")));
        let read = blocks("- one\n- tw");
        assert!(matches!(&read[0], Block::List { items, .. } if items.len() == 2));
    }
}

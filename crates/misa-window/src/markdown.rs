//! Draws Markdown: chat answers and notes. Both pages use `Markdown` so a
//! heading, a list or a piece of code looks the same in each, and no
//! Markdown marker (`**`, a leading `#`, a code fence) reaches the screen.
//! Every piece is drawn as an element with text inside it; nothing here
//! hands the page a string of HTML, so a note cannot add markup of its own.

use std::ops::Range;

use dioxus::prelude::*;
use pulldown_cmark::{Alignment, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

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
#[derive(Default, Debug, Clone, PartialEq)]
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
#[derive(Debug, Clone, PartialEq)]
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

/// A Markdown text as a column of blocks.
#[component]
pub fn Markdown(text: String, #[props(into, optional)] class: Option<String>) -> Element {
    let class = class.unwrap_or_default();
    rsx! {
        div { "data-name": "Markdown", class: "flex min-w-0 flex-col gap-3 text-sm leading-relaxed {class}",
            Column { blocks: blocks(&text) }
        }
    }
}

#[component]
fn Column(blocks: Vec<Block>) -> Element {
    rsx! {
        for block in blocks {
            Drawn { block }
        }
    }
}

#[component]
fn Drawn(block: Block) -> Element {
    match block {
        Block::Paragraph(line) => rsx! { p { class: "wrap-break-word", Words { line } } },
        Block::Heading(level, line) => {
            let class = match level {
                1 => "mt-2 text-xl font-semibold tracking-tight",
                2 => "mt-2 text-base font-semibold tracking-tight",
                _ => "mt-1 text-sm font-semibold",
            };
            rsx! { div { role: "heading", "aria-level": "{level}", class: "{class}", Words { line } } }
        }
        Block::List { start, items } => rsx! {
            div { role: "list", class: "flex flex-col gap-1",
                for (index, item) in items.into_iter().enumerate() {
                    div { role: "listitem", class: "flex gap-2",
                        span { class: "min-w-4 shrink-0 text-muted-foreground",
                            match start {
                                Some(first) => format!("{}.", first + index as u64),
                                None => "\u{2022}".to_string(),
                            }
                        }
                        div { class: "flex min-w-0 flex-1 flex-col gap-1", Column { blocks: item } }
                    }
                }
            }
        },
        Block::Code(code) => rsx! {
            pre { class: "overflow-x-auto rounded-md bg-muted px-3 py-2 font-mono text-xs leading-normal", "{code}" }
        },
        Block::Quote(inside) => rsx! {
            div { class: "flex flex-col gap-3 border-l-2 pl-3 text-muted-foreground", Column { blocks: inside } }
        },
        Block::Rule => rsx! { div { role: "separator", class: "h-px bg-border" } },
        Block::Table { align, head, rows } => {
            let side = move |at: usize| match align.get(at) {
                Some(Alignment::Right) => "text-right",
                Some(Alignment::Center) => "text-center",
                _ => "text-left",
            };
            rsx! {
                div { class: "overflow-x-auto",
                    table { class: "w-full text-sm",
                        if !head.is_empty() {
                            thead {
                                tr { class: "border-b",
                                    for (at, line) in head.into_iter().enumerate() {
                                        th { class: "px-2 py-1.5 font-medium text-muted-foreground {side(at)}", Words { line } }
                                    }
                                }
                            }
                        }
                        tbody {
                            for cells in rows {
                                tr { class: "border-b last:border-0",
                                    for (at, line) in cells.into_iter().enumerate() {
                                        td { class: "px-2 py-1.5 align-top {side(at)}", Words { line } }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Only web and mail links open; anything else (a file, an app's own link)
/// stays as text, because a note or an answer could hold any link.
fn opens(url: &str) -> bool {
    crate::open::is_safe_link(url)
}

/// One line of running text. Each run of one look is its own span; a run
/// under a link that may open is a link the keyboard can reach.
#[component]
fn Words(line: Inline) -> Element {
    let runs: Vec<(String, Look, Option<String>)> = line
        .looks
        .iter()
        .map(|(range, look)| {
            let link = line
                .links
                .iter()
                .find(|(over, url)| over.start <= range.start && range.end <= over.end && opens(url))
                .map(|(_, url)| url.clone());
            (line.text[range.clone()].to_string(), *look, link)
        })
        .collect();
    rsx! {
        for (words, look, link) in runs {
            if let Some(url) = link {
                span {
                    role: "link",
                    tabindex: "0",
                    title: "{url}",
                    class: "cursor-pointer underline underline-offset-4 {look.class()}",
                    onclick: { let url = url.clone(); move |_| follow(&url) },
                    onkeydown: move |event| {
                        if event.key() == Key::Enter {
                            follow(&url);
                        }
                    },
                    "{words}"
                }
            } else if look == Look::default() {
                "{words}"
            } else {
                span { class: "{look.class()}", "{words}" }
            }
        }
    }
}

pub(crate) fn follow(url: &str) {
    if let Err(error) = crate::open::open_link(url) {
        eprintln!("could not open the link: {error:#}");
    }
}

impl Look {
    fn class(self) -> String {
        let mut class = Vec::new();
        if self.strong {
            class.push("font-semibold");
        }
        if self.emphasis {
            class.push("italic");
        }
        if self.code {
            class.push("rounded bg-muted px-1 py-0.5 font-mono text-xs");
        }
        if self.struck {
            class.push("line-through decoration-muted-foreground");
        }
        if self.link {
            class.push("underline-offset-4");
        }
        class.join(" ")
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn html(text: &str) -> String {
        let mut dom = VirtualDom::new_with_props(Markdown, MarkdownProps { text: text.to_string(), class: None });
        dom.rebuild_in_place();
        dioxus_ssr::render(&dom)
    }

    #[test]
    fn the_page_shows_no_markdown_marks() {
        let page = html(LONG_NOTE);
        for mark in ["**", "```", "## ", "](", "| ---"] {
            assert!(!page.contains(mark), "{mark} reached the page");
        }
        assert!(page.contains("aria-level=\"2\""), "{page}");
        assert!(page.contains("<table"), "{page}");
        assert!(page.contains("role=\"listitem\""), "{page}");
    }

    #[test]
    fn markup_inside_the_text_is_shown_as_text() {
        let page = html("Hello <script>alert(1)</script> and <img src=x onerror=alert(1)>\n\n<div onclick=\"x()\">block</div>");
        assert!(!page.contains("<script"), "{page}");
        assert!(!page.contains("<img"), "{page}");
        assert!(!page.contains("<div onclick"), "{page}");
        assert!(page.contains("&#60;script&#62;alert(1)"), "the text is shown, escaped: {page}");
    }

    #[test]
    fn only_a_web_or_mail_link_is_drawn_as_a_link() {
        let page = html("[site](https://example.com/a) and [file](file:///etc/passwd) and [code](javascript:alert(1))");
        assert_eq!(page.matches("role=\"link\"").count(), 1, "{page}");
        assert!(page.contains("title=\"https://example.com/a\""), "{page}");
        assert!(!page.contains("file:///"), "{page}");
        assert!(!page.contains("javascript:"), "{page}");
        assert!(!page.contains("href"), "the page never navigates; links go through open_link: {page}");
        assert!(page.contains("file") && page.contains("code"), "the words of a refused link stay: {page}");
    }

    #[test]
    fn a_right_aligned_column_is_drawn_on_the_right() {
        let page = html("| Name | Count |\n| :--- | ---: |\n| a | 1 |");
        assert_eq!(page.matches("text-right").count(), 2, "{page}");
    }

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

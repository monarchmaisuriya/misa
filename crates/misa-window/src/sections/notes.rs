//! Notes: what the notes runner wrote about each day, read from
//! `<data dir>/notes/<job>/<YYYY-MM-DD>.md`.

use crate::controls::{action, Look};
use crate::sections::{capitalised, date_in_words, list_pane, list_row, page, says};
use crate::theme::{Theme, Type, MAIN_MIN, READING};
use gpui::{div, prelude::*, relative, AnyElement, Context, Role, Window};
use misa_time::NaiveDate;
use std::path::{Path, PathBuf};

/// 18:00 is when the daily note job runs (misa-jobs, job_file.rs).
pub const NO_NOTES: &str = "Notes appear after 18:00 when a notes runner is chosen.";

#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub date: NaiveDate,
    /// The job that wrote it, which is also its folder's name.
    pub job: String,
    pub path: PathBuf,
}

/// Every note under `folder`, newest day first. No folder means no notes yet.
pub fn list(folder: &Path) -> std::io::Result<Vec<Note>> {
    let jobs = match std::fs::read_dir(folder) {
        Ok(jobs) => jobs,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut notes = Vec::new();
    for job in jobs {
        let job = job?;
        if !job.file_type()?.is_dir() {
            continue;
        }
        for file in std::fs::read_dir(job.path())? {
            let path = file?.path();
            let day = path.extension().filter(|&kind| kind == "md").and(path.file_stem()).and_then(|stem| stem.to_str());
            if let Some(date) = day.and_then(|day| NaiveDate::parse_from_str(day, "%Y-%m-%d").ok()) {
                notes.push(Note { date, job: job.file_name().to_string_lossy().into_owned(), path });
            }
        }
    }
    notes.sort_by(|a, b| b.date.cmp(&a.date).then_with(|| a.job.cmp(&b.job)));
    Ok(notes)
}

pub struct Notes {
    folder: PathBuf,
    pub(crate) notes: Result<Vec<Note>, String>,
    open: usize,
    /// The open note's text.
    text: Option<Result<String, String>>,
    /// True when notes are sealed on disk, so Finder could only show unreadable files.
    sealed: bool,
}

impl Notes {
    pub fn new(data_dir: &Path) -> Self {
        let mut notes = Self {
            folder: data_dir.join("notes"),
            notes: Ok(Vec::new()),
            open: 0,
            text: None,
            sealed: misa_db::has_data_key(),
        };
        notes.reload();
        notes
    }

    /// Finder shows the notes only while they are plain files.
    fn folder_can_open(&self) -> bool {
        !self.sealed && self.folder.is_dir()
    }

    /// Reads the folder again and keeps the open note open.
    pub fn reload(&mut self) {
        let was = self.open_note().map(|note| note.path.clone());
        self.notes = list(&self.folder).map_err(|error| error.to_string());
        let open = match (&self.notes, was) {
            (Ok(notes), Some(path)) => notes.iter().position(|note| note.path == path).unwrap_or(0),
            _ => 0,
        };
        self.show(open);
    }

    fn open_note(&self) -> Option<&Note> {
        self.notes.as_ref().ok()?.get(self.open)
    }

    fn show(&mut self, position: usize) {
        self.open = position;
        self.text = self.open_note().map(|note| misa_db::sealed::read_data_text(&note.path).map_err(|error| error.to_string()));
    }

    fn list_rows(&self, notes: &[Note], theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        list_pane("notes", theme)
            .role(Role::List)
            .children(notes.iter().enumerate().map(|(position, note)| {
                let open = position == self.open;
                let (day, job) = (date_in_words(note.date), capitalised(&note.job));
                list_row(("note", position), format!("{day}, {job}"), open, theme)
                    .aria_selected(open)
                    .child(div().flex_none().child(day))
                    .child(div().flex_1().min_w_0().truncate().text_right().text_color(theme.muted).child(job))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.show(position);
                        cx.notify();
                    }))
            }))
    }

    fn reader(&self, theme: Theme) -> impl IntoElement {
        let lines: Vec<AnyElement> = match &self.text {
            None => Vec::new(),
            Some(Err(error)) => vec![says(format!("Couldn't read this note: {error}"), theme).px_0().into_any_element()],
            Some(Ok(text)) => text.lines().map(|line| line_of_note(line, theme)).collect(),
        };
        div()
            .id("note")
            .role(Role::Document)
            .flex_1()
            .min_w(MAIN_MIN)
            .px_6()
            .py_4()
            .overflow_y_scroll()
            .child(div().flex().flex_col().max_w(READING).line_height(relative(1.5)).children(lines))
    }
}

/// A heading (`#` to `######`) set in its own size, a `- ` or `* ` line as a
/// bulleted item, and any other line as it is.
fn line_of_note(line: &str, theme: Theme) -> AnyElement {
    let level = line.chars().take_while(|&c| c == '#').count();
    let heading = (1..=6).contains(&level).then(|| line[level..].strip_prefix(' ')).flatten();
    let item = line.trim_start().strip_prefix("- ").or_else(|| line.trim_start().strip_prefix("* "));
    match (heading, level) {
        (Some(words), 1) => div().id("heading").role(Role::Heading).aria_level(1).mt_4().mb_1().title().child(words.to_string()),
        (Some(words), 2) => div().id("heading").role(Role::Heading).aria_level(2).mt_4().mb_1().heading().child(words.to_string()),
        (Some(words), level) => div().id("heading").role(Role::Heading).aria_level(level).mt_2().label().child(words.to_string()),
        (None, _) if line.trim().is_empty() => return div().h_2().into_any_element(),
        (None, _) if item.is_some() => {
            let words = item.unwrap_or_default().to_string();
            return div()
                .flex()
                .gap_2()
                .pl_1()
                .text_color(theme.text)
                .child(div().flex_none().text_color(theme.muted).child("•"))
                .child(div().flex_1().min_w_0().child(words))
                .into_any_element();
        }
        (None, _) => return div().text_color(theme.text).child(line.to_string()).into_any_element(),
    }
    .into_any_element()
}

impl Render for Notes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        let folder = self.folder.clone();
        let open_folder = self.folder_can_open().then(|| {
            action("open-folder", "Open folder", None, Look::Primary, true, theme)
                .on_click(move |_, _, cx| cx.open_with_system(&folder))
        });
        let body = match &self.notes {
            Err(error) => says(format!("Couldn't read the notes folder: {error}"), theme).into_any_element(),
            Ok(notes) if notes.is_empty() => says(NO_NOTES, theme).into_any_element(),
            Ok(notes) => div()
                .flex()
                .size_full()
                .child(self.list_rows(notes, theme, cx))
                .child(self.reader(theme))
                .into_any_element(),
        };
        page("Notes", "notebook-pen", open_folder, body, theme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sections::harness::Shown;
    use crate::theme::LIST_MIN;
    use gpui::px;

    fn write(folder: &Path, name: &str, text: &str) {
        let file = folder.join("notes").join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    fn date(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn notes_list_newest_day_first_and_skip_other_files() {
        let folder = tempfile::tempdir().unwrap();
        write(folder.path(), "daily/2026-12-20.md", "# Sunday");
        write(folder.path(), "daily/2026-12-21.md", "# Monday");
        write(folder.path(), "weekly/2026-12-21.md", "# Week");
        write(folder.path(), "daily/draft.md", "not a day");
        write(folder.path(), "daily/2026-12-22.txt", "not a note");
        write(folder.path(), "stray.md", "outside a job");
        let found: Vec<_> = list(&folder.path().join("notes"))
            .unwrap()
            .into_iter()
            .map(|note| (note.date, note.job))
            .collect();
        assert_eq!(
            found,
            vec![(date("2026-12-21"), "daily".into()), (date("2026-12-21"), "weekly".into()), (date("2026-12-20"), "daily".into())]
        );
    }

    /// At its narrowest the list is `LIST_MIN` wide. A long job name must end in "..."
    /// inside the list's padding, not run on and get cut off at the list's edge.
    #[test]
    fn a_long_job_name_stays_inside_the_narrowest_list() {
        use crate::sections::harness::uneven_rows;
        let folder = tempfile::tempdir().unwrap();
        write(folder.path(), "weekly-engineering-review-and-planning/2026-12-21.md", "# Week");
        let path = folder.path().to_path_buf();
        let width = LIST_MIN + MAIN_MIN;
        let mut shown = Shown::sized(gpui::size(width, px(480.)), move |_, _| Notes::new(&path));
        let image = shown.picture();
        // The list pads its rows by 8 px and ends in a 1 px line.
        assert!(uneven_rows(&image, width, px(8.), LIST_MIN - px(8.)) > 0, "the list drew no rows");
        assert_eq!(uneven_rows(&image, width, LIST_MIN - px(8.), LIST_MIN - px(1.)), 0, "a row ran into the list's edge");
    }

    #[test]
    fn no_notes_folder_means_no_notes() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(list(&folder.path().join("notes")).unwrap(), Vec::new());
    }

    #[test]
    fn the_newest_note_opens_and_another_can_be_read() {
        let folder = tempfile::tempdir().unwrap();
        write(folder.path(), "daily/2026-12-20.md", "# Sunday\n\nRested.");
        write(folder.path(), "daily/2026-12-21.md", "# Monday\n\n## Work\n- Wrote the calls list\n### Later\nShipped.");
        let path = folder.path().to_path_buf();
        let mut shown = Shown::new(move |_, _| Notes::new(&path));
        let text = |shown: &mut Shown<Notes>| shown.act(|this, _, _| this.text.clone().unwrap().unwrap());
        assert!(text(&mut shown).starts_with("# Monday"));
        shown.draw("notes");
        shown.act(|this, _, _| this.show(1));
        assert_eq!(text(&mut shown), "# Sunday\n\nRested.");

        write(folder.path(), "daily/2026-12-22.md", "# Tuesday");
        shown.act(|this, _, _| this.reload());
        assert_eq!(text(&mut shown), "# Sunday\n\nRested.", "a new note moved the open one");
        assert_eq!(shown.act(|this, _, _| this.notes.as_ref().unwrap().len()), 3);
    }

    #[test]
    fn the_folder_button_is_offered_only_for_plain_notes() {
        let folder = tempfile::tempdir().unwrap();
        write(folder.path(), "daily/2026-12-21.md", "# Sunday");
        let path = folder.path().to_path_buf();
        let mut shown = Shown::new(move |_, _| Notes::new(&path));
        shown.act(|this, _, _| this.sealed = false);
        assert!(shown.act(|this, _, _| this.folder_can_open()));
        shown.act(|this, _, _| this.sealed = true);
        assert!(!shown.act(|this, _, _| this.folder_can_open()), "Finder would show sealed files");
    }

    #[test]
    fn an_empty_folder_says_what_fills_it() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().to_path_buf();
        let mut shown = Shown::new(move |_, _| Notes::new(&path));
        assert_eq!(shown.act(|this, _, _| this.notes.clone()), Ok(Vec::new()));
        shown.draw("notes-empty");
    }
}

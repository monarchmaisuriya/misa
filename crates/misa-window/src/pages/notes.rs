//! The Notes page: the notes Misa wrote, one open at a time.
//!
//! Notes are files `<data_dir>/notes/<job>/<YYYY-MM-DD>.md`, read from disk.
//! `Notes` holds what the page knows, `NotesView` draws it, and `NotesPage`
//! reads the folder each time the page opens.

use std::path::{Path, PathBuf};

use dioxus::prelude::*;
use icons::{FolderOpen, List, NotebookPen};
use misa_time::NaiveDate;

use crate::app::{Section, Shell, Start};
use crate::markdown::Markdown;
use crate::parts::{Failed, Page, capitalised, date_in_words, LIST_ROW};
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle};

const NO_NOTES: &str = "Notes appear after 18:00 when a notes runner is chosen.";

/// One note file: the day it is about and the job that wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub date: NaiveDate,
    pub job: String,
    pub path: PathBuf,
}

/// The notes under `folder`, newest day first, then by job name. Only
/// sub-folders are jobs, and only `.md` files named after a day are notes.
/// A missing folder holds no notes.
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
            let day = path.file_stem().and_then(|stem| stem.to_str()).and_then(|stem| NaiveDate::parse_from_str(stem, "%Y-%m-%d").ok());
            if let (Some(date), true) = (day, path.extension().is_some_and(|extension| extension == "md")) {
                notes.push(Note { date, job: job.file_name().to_string_lossy().into_owned(), path });
            }
        }
    }
    notes.sort_by(|a, b| b.date.cmp(&a.date).then_with(|| a.job.cmp(&b.job)));
    Ok(notes)
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Text {
    #[default]
    None,
    Read(String),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Notes {
    /// False until the folder was read once.
    pub read: bool,
    /// Why the folder could not be read.
    pub failed: Option<String>,
    pub notes: Vec<Note>,
    pub open: Option<PathBuf>,
    pub text: Text,
    /// True while the list of notes shows in place of the open note.
    pub picking: bool,
    /// True when the notes are plain files in a folder that exists, so Finder can show them.
    pub folder_opens: bool,
}

impl Notes {
    /// Reads the folder again. The open note stays open while its file is
    /// still there, and its text is read again; otherwise the newest opens.
    /// `sealed` says the notes are encrypted on disk.
    pub fn reload(&mut self, folder: &Path, sealed: bool) {
        self.read = true;
        self.folder_opens = !sealed && folder.is_dir();
        match list(folder) {
            Ok(notes) => {
                self.failed = None;
                self.notes = notes;
                let kept = self.open.take().filter(|open| self.notes.iter().any(|note| &note.path == open));
                match kept.or_else(|| self.notes.first().map(|note| note.path.clone())) {
                    Some(path) => self.show(path),
                    None => self.text = Text::None,
                }
            }
            Err(error) => self.failed = Some(format!("Couldn't read the notes folder: {error}")),
        }
    }

    /// Opens a listed note and leaves the list.
    pub fn pick(&mut self, path: &Path) {
        if self.notes.iter().any(|note| note.path == path) {
            self.picking = false;
            self.show(path.to_path_buf());
        }
    }

    fn show(&mut self, path: PathBuf) {
        self.text = match misa_db::sealed::read_data_text(&path) {
            Ok(text) => Text::Read(text),
            Err(error) => Text::Failed(format!("Couldn't read this note: {error}")),
        };
        self.open = Some(path);
    }

    pub fn open_note(&self) -> Option<&Note> {
        self.open.as_ref().and_then(|open| self.notes.iter().find(|note| &note.path == open))
    }
}

#[component]
pub fn NotesView(
    notes: Notes,
    /// Why the folder did not open in Finder.
    folder_failed: Option<String>,
    on_pick: EventHandler<PathBuf>,
    on_all: EventHandler<()>,
    on_folder: EventHandler<()>,
) -> Element {
    let folder = notes.folder_opens.then(|| {
        rsx! {
            Button { variant: ButtonVariant::Outline, size: ButtonSize::Sm, onclick: move |_| on_folder.call(()),
                FolderOpen { class: "size-4" }
                "Open folder"
            }
        }
    });
    let open = notes.open_note().filter(|_| !notes.picking).cloned();
    let Some(note) = open else {
        return rsx! {
            Page { title: "Notes", action: folder,
                if let Some(failed) = folder_failed {
                    Failed { "{failed}" }
                }
                if let Some(failed) = &notes.failed {
                    Failed { "{failed}" }
                } else if !notes.read {
                    p { role:"status", "Loading notes…" }
                } else if notes.notes.is_empty() {
                    Empty {
                        EmptyHeader {
                            EmptyMedia { variant: EmptyMediaVariant::Icon, NotebookPen {} }
                            EmptyTitle { "No notes yet" }
                            EmptyDescription { "{NO_NOTES}" }
                        }
                    }
                } else {
                    ul { class: "flex flex-col divide-y overflow-hidden rounded-lg border",
                        for listed in notes.notes.iter().cloned() {
                            li { key: "{listed.path.display()}",
                                button {
                                    r#type: "button",
                                    "aria-current": if notes.open.as_ref() == Some(&listed.path) { "true" },
                                    class: "{LIST_ROW} justify-between",
                                    onclick: {
                                        let path = listed.path.clone();
                                        move |_| on_pick.call(path.clone())
                                    },
                                    span { class: "font-medium", "{date_in_words(listed.date)}" }
                                    span { class: "flex min-w-0 items-center gap-2 text-muted-foreground",
                                        span { class: "truncate", "{capitalised(&listed.job)}" }
                                        icons::ChevronRight { class: "size-4 shrink-0" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        };
    };
    let several = notes.notes.len() > 1;
    rsx! {
        Page {
            title: date_in_words(note.date),
            about: capitalised(&note.job),
            action: rsx! {
                if several {
                    Button { variant: ButtonVariant::Outline, size: ButtonSize::Sm, onclick: move |_| on_all.call(()),
                        List { class: "size-4" }
                        "All notes"
                    }
                }
                {folder}
            },
            if let Some(failed) = folder_failed {
                Failed { "{failed}" }
            }
            if let Some(failed) = &notes.failed {
                Failed { "{failed}" }
            }
            match &notes.text {
                Text::None => rsx! {},
                Text::Failed(error) => rsx! { Failed { "{error}" } },
                Text::Read(text) => rsx! {
                    div { role: "document", "aria-label": "Note", Markdown { text: text.clone() } }
                },
            }
        }
    }
}

/// The page, joined to the notes folder. It stays mounted while another page
/// shows, so the open note stays open.
#[component]
pub fn NotesPage() -> Element {
    let start = use_context::<Start>();
    let shell = use_context::<Shell>();
    let mut notes = use_signal(Notes::default);
    let mut folder_failed = use_signal(|| None::<String>);
    let folder = use_signal(|| start.data_dir.join("notes"));

    // The folder is read each time the page opens.
    use_effect(move || {
        if (shell.nav)().open == Section::Notes {
            folder_failed.set(None);
            notes.write().reload(&folder.peek(), misa_db::has_data_key());
        }
    });

    rsx! {
        NotesView {
            notes: notes.read().clone(),
            folder_failed: folder_failed.read().clone(),
            on_pick: move |path: PathBuf| notes.write().pick(&path),
            on_all: move |_| notes.write().picking = true,
            on_folder: move |_| {
                let opened = std::process::Command::new("/usr/bin/open").arg("--").arg(&*folder.peek()).status();
                folder_failed.set(match opened {
                    Ok(status) if status.success() => None,
                    Ok(status) => Some(format!("Couldn't open the notes folder: open ended with {status}")),
                    Err(error) => Some(format!("Couldn't open the notes folder: {error}")),
                });
            },
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn pending_notes_explain_the_wait() {
        let body = html(Notes::default(), None);
        assert!(body.contains("role=\"status\"") && body.contains("Loading notes"));
        assert!(!body.contains("No notes yet"));
    }

    use super::*;

    fn write(folder: &Path, job: &str, file: &str, text: &str) -> PathBuf {
        std::fs::create_dir_all(folder.join(job)).unwrap();
        let path = folder.join(job).join(file);
        std::fs::write(&path, text).unwrap();
        path
    }

    fn html(notes: Notes, folder_failed: Option<String>) -> String {
        #[component]
        fn Shown(notes: Notes, folder_failed: Option<String>) -> Element {
            rsx! { NotesView { notes, folder_failed, on_pick: |_| {}, on_all: |_| {}, on_folder: |_| {} } }
        }
        let mut dom = VirtualDom::new_with_props(Shown, ShownProps { notes, folder_failed });
        dom.rebuild_in_place();
        crate::page::keep_sample(dioxus_ssr::render(&dom))
    }

    #[test]
    fn notes_list_newest_day_first_then_by_job_and_skip_other_files() {
        let folder = tempfile::tempdir().unwrap();
        write(folder.path(), "daily", "2026-12-21.md", "old");
        write(folder.path(), "daily", "2026-12-22.md", "new");
        write(folder.path(), "calls", "2026-12-22.md", "call");
        write(folder.path(), "daily", "readme.md", "not a day");
        write(folder.path(), "daily", "2026-12-20.txt", "not markdown");
        std::fs::write(folder.path().join("2026-12-19.md"), "not in a job").unwrap();
        let found = list(folder.path()).unwrap();
        assert_eq!(
            found.iter().map(|note| (note.date.to_string(), note.job.as_str())).collect::<Vec<_>>(),
            [("2026-12-22".to_string(), "calls"), ("2026-12-22".to_string(), "daily"), ("2026-12-21".to_string(), "daily")]
        );
        assert_eq!(list(&folder.path().join("missing")).unwrap(), Vec::new());
    }

    #[test]
    fn the_newest_note_opens_first_and_draws_as_markdown() {
        let folder = tempfile::tempdir().unwrap();
        write(folder.path(), "daily", "2026-12-01.md", "# Old day\n\nNothing.");
        write(folder.path(), "daily", "2026-12-03.md", "# Shipped\n\n- the **calls** list");
        let mut notes = Notes::default();
        notes.reload(folder.path(), false);
        assert_eq!(notes.open_note().unwrap().date.to_string(), "2026-12-03");
        let shown = html(notes.clone(), None);
        crate::app::shared_sample::preview("notes-detail", &shown);
        assert!(shown.contains(">Thu 3 Dec 2026<") && shown.contains(">Daily<"));
        assert!(shown.contains("role=\"document\"") && shown.contains("Shipped") && shown.contains(">calls<"));
        assert!(shown.contains("All notes") && shown.contains("Open folder"));
        assert!(!shown.contains("Old day"));

        // The list shows in place of the note, and a pick opens that note.
        notes.picking = true;
        let listed = html(notes.clone(), None);
        crate::app::shared_sample::preview("notes-list", &listed);
        assert!(listed.contains(">Notes<") && listed.contains("Tue 1 Dec 2026") && listed.contains("aria-current=\"true\""));
        let older = notes.notes[1].path.clone();
        notes.pick(&older);
        assert!(!notes.picking);
        assert!(html(notes, None).contains("Old day"));
    }

    #[test]
    fn a_reload_keeps_the_open_note_open_and_reads_its_text_again() {
        let folder = tempfile::tempdir().unwrap();
        let first = write(folder.path(), "daily", "2026-12-01.md", "before");
        let mut notes = Notes::default();
        notes.reload(folder.path(), false);
        assert_eq!(notes.text, Text::Read("before".into()));

        write(folder.path(), "daily", "2026-12-02.md", "a newer day");
        std::fs::write(&first, "after").unwrap();
        notes.reload(folder.path(), false);
        assert_eq!(notes.notes.len(), 2);
        assert_eq!((notes.open.as_deref(), &notes.text), (Some(first.as_path()), &Text::Read("after".into())));

        // When the open note's file is gone, the newest note opens.
        std::fs::remove_file(&first).unwrap();
        notes.reload(folder.path(), false);
        assert_eq!(notes.text, Text::Read("a newer day".into()));
    }

    #[test]
    fn no_notes_a_folder_that_cannot_be_read_and_a_note_that_cannot_be_read_say_so() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(html(Notes::default(), None).matches("<h1").count(), 1, "nothing but the title before the first read");
        let mut notes = Notes::default();
        notes.reload(&folder.path().join("notes"), false);
        let shown = html(notes.clone(), None);
        assert!(shown.contains("No notes yet") && shown.contains("Notes appear after 18:00 when a notes runner is chosen."));
        assert!(!shown.contains("Open folder"), "there is no folder to open");

        let file = folder.path().join("a-file");
        std::fs::write(&file, "").unwrap();
        notes.reload(&file, false);
        assert!(html(notes, None).contains("Couldn&#39;t read the notes folder: "));

        let path = write(folder.path(), "daily", "2026-12-01.md", "");
        std::fs::write(&path, [0xff, 0xfe, 0x00]).unwrap();
        let mut notes = Notes::default();
        notes.reload(folder.path(), false);
        assert!(html(notes, None).contains("Couldn&#39;t read this note: "));
    }

    #[test]
    fn sealed_notes_offer_no_folder_and_a_failed_open_is_said() {
        let folder = tempfile::tempdir().unwrap();
        write(folder.path(), "daily", "2026-12-01.md", "text");
        let mut notes = Notes::default();
        notes.reload(folder.path(), true);
        let shown = html(notes.clone(), None);
        assert!(!shown.contains("Open folder") && !shown.contains("All notes"));
        notes.reload(folder.path(), false);
        let shown = html(notes, Some("Couldn't open the notes folder: no Finder".into()));
        assert!(shown.contains("Open folder") && shown.contains("role=\"alert\"") && shown.contains("no Finder"));
    }
}

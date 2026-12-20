//! Where Linear issues stand: an issue's stage from its status, and a
//! project read with where each of its open issues stands, for [3] on the
//! Issues screen and the issue tab.

use issues::Backend;

/// Where an issue stands, as its status's kind in Linear says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    NotStarted,
    Going,
    Done,
    Canceled,
}

/// An issue as Linear has it, with where it stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    pub id: String,
    pub title: String,
    pub project: Option<String>,
    pub state: String,
    pub stage: Stage,
    /// The issues blocking it that are not done yet.
    pub blocked_by: Vec<String>,
}

impl From<linear::Standing> for Planned {
    fn from(s: linear::Standing) -> Self {
        Planned {
            stage: stage(s.kind.as_deref(), &s.state),
            blocked_by: s
                .blocked_by
                .into_iter()
                .filter(|l| !l.is_done)
                .map(|l| l.id)
                .collect(),
            id: s.id,
            title: s.title,
            project: s.project,
            state: s.state,
        }
    }
}

/// The project `id` as `backend` has it, and where each of its open
/// issues stands, what blocks it included, in the project's order: open
/// being neither done nor canceled.
pub fn project(backend: &dyn Backend, id: &str) -> Result<ProjectRead, String> {
    let project = with_blockers(backend, id)?;
    let open = project
        .issues
        .iter()
        .cloned()
        .map(Planned::from)
        .filter(|issue| is_open(issue.stage))
        .collect();
    Ok((project, open))
}

/// The project `id` as `backend` has it, with what blocks each of its open
/// issues on its row. Linear refuses a project read that asks for every
/// issue's relations as too large, so the open ones' are read apart.
pub fn with_blockers(backend: &dyn Backend, id: &str) -> Result<linear::Project, String> {
    let mut project = backend.project(id)?;
    let open: Vec<String> = project
        .issues
        .iter()
        .filter(|i| is_open(stage(i.kind.as_deref(), &i.state)))
        .map(|i| i.id.clone())
        .collect();
    if open.is_empty() {
        return Ok(project);
    }
    for read in backend.standings(&open)? {
        if let Some(row) = project.issues.iter_mut().find(|i| i.id == read.id) {
            row.blocked_by = read.blocked_by;
        }
    }
    Ok(project)
}

/// A project as read for the Issues screen's [3]: it, and its open issues.
pub type ProjectRead = (linear::Project, Vec<Planned>);

/// An issue at `stage` is still to be done: neither done nor canceled.
pub fn is_open(stage: Stage) -> bool {
    matches!(stage, Stage::NotStarted | Stage::Going)
}

/// The stage of a status: by its type, or, from a source that gives none,
/// a ticket plugin's, by its name, so one done or under way there is not
/// offered to pick up.
pub fn stage(kind: Option<&str>, name: &str) -> Stage {
    match kind {
        Some("started") => Stage::Going,
        Some("completed") => Stage::Done,
        Some("canceled" | "duplicate") => Stage::Canceled,
        Some(_) => Stage::NotStarted,
        None => match name.to_lowercase().as_str() {
            "done" | "closed" | "completed" | "merged" | "resolved" => Stage::Done,
            "canceled" | "cancelled" | "duplicate" | "won't do" => Stage::Canceled,
            "in progress" | "in review" | "started" | "doing" => Stage::Going,
            _ => Stage::NotStarted,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A source with ANB-1 done, ANB-2 under way, ANB-3 canceled and ANB-4
    /// to do, waiting on ANB-1 and ANB-2; it names each one's status and,
    /// `has_kinds`, gives its type, as Linear does.
    struct Fake {
        has_kinds: bool,
        is_down: bool,
    }

    impl Backend for Fake {
        fn name(&self) -> &str {
            "work"
        }

        fn list(&self, _: &issues::Filters) -> Result<Vec<linear::Issue>, String> {
            Ok(Vec::new())
        }

        fn detail(&self, id: &str) -> Result<linear::Detail, String> {
            if self.is_down {
                return Err("work: unavailable".into());
            }
            let link = |id: &str, is_done| linear::Link {
                kind: "blocked by".into(),
                id: id.into(),
                title: String::new(),
                state: String::new(),
                is_done,
                is_started: false,
            };
            let state = match id {
                "ANB-1" => "Done",
                "ANB-2" => "In Progress",
                "ANB-3" => "Cancelled",
                "ANB-4" => "Todo",
                _ => return Err(format!("no {id}")),
            };
            Ok(linear::Detail {
                issue: linear::Issue {
                    id: id.into(),
                    title: format!("{id} title"),
                    state: state.into(),
                    project: Some("treetop panels".into()),
                    ..linear::Issue::default()
                },
                comments: Vec::new(),
                links: if id == "ANB-4" {
                    vec![link("ANB-1", true), link("ANB-2", false)]
                } else {
                    Vec::new()
                },
            })
        }

        fn standings(&self, ids: &[String]) -> Result<Vec<linear::Standing>, String> {
            // Out of order, as Linear answers.
            let mut found = Vec::new();
            for id in ids.iter().rev() {
                let Ok(detail) = self.detail(id) else {
                    continue;
                };
                let kind = match id.as_str() {
                    "ANB-1" => "completed",
                    "ANB-2" => "started",
                    "ANB-3" => "canceled",
                    _ => "backlog",
                };
                found.push(linear::Standing {
                    id: detail.issue.id,
                    title: detail.issue.title,
                    project: detail.issue.project,
                    state: if self.has_kinds {
                        "Custom".into()
                    } else {
                        detail.issue.state
                    },
                    kind: self.has_kinds.then(|| kind.into()),
                    blocked_by: detail.links,
                });
            }
            if found.is_empty() {
                return Err("work: unavailable".into());
            }
            Ok(found)
        }

        /// p1, from ANB-4 down to ANB-1, as a project's
        /// issues come without what blocks them.
        fn project(&self, id: &str) -> Result<linear::Project, String> {
            let mut issues = self.standings(&[
                "ANB-1".into(),
                "ANB-2".into(),
                "ANB-3".into(),
                "ANB-4".into(),
            ])?;
            for issue in &mut issues {
                issue.blocked_by.clear();
            }
            Ok(linear::Project {
                id: id.into(),
                name: "treetop panels".into(),
                issues,
                ..linear::Project::default()
            })
        }
    }

    #[test]
    fn each_issue_stands_where_its_status_type_says_else_its_name() {
        for has_kinds in [true, false] {
            let fake = Fake {
                has_kinds,
                is_down: false,
            };
            let (project, _) = project(&fake, "p1").unwrap();
            let read: Vec<Planned> = project.issues.into_iter().map(Planned::from).collect();
            let stages: Vec<(&str, Stage)> =
                read.iter().map(|p| (p.id.as_str(), p.stage)).collect();
            assert_eq!(
                stages,
                [
                    ("ANB-4", Stage::NotStarted),
                    ("ANB-3", Stage::Canceled),
                    ("ANB-2", Stage::Going),
                    ("ANB-1", Stage::Done),
                ],
                "types: {has_kinds}"
            );
            assert_eq!(read[0].project.as_deref(), Some("treetop panels"));
        }
    }

    #[test]
    fn a_source_that_cannot_be_read_says_why_rather_than_that_nothing_was_made() {
        let fake = Fake {
            has_kinds: true,
            is_down: true,
        };
        assert_eq!(project(&fake, "p1").err(), Some("work: unavailable".into()));
    }

    /// ANB-123: [3] on Issues lists a project's open issues in its order,
    /// with what blocks each, which a project's own read leaves out.
    #[test]
    fn a_project_is_read_with_where_each_open_issue_stands() {
        let fake = Fake {
            has_kinds: true,
            is_down: false,
        };
        let (project, open) = project(&fake, "p1").unwrap();
        assert_eq!(project.issues.len(), 4, "the bar counts them all");
        let open: Vec<(&str, &[String])> = open
            .iter()
            .map(|p| (p.id.as_str(), p.blocked_by.as_slice()))
            .collect();
        assert_eq!(
            open,
            [("ANB-4", &["ANB-2".to_string()][..]), ("ANB-2", &[][..])],
            "ANB-1 done and ANB-3 canceled are left out"
        );
    }
}

//! The Issues screen's requests, run on a thread of their own so the screen
//! never waits on the network. Of the lists and details asked for while one
//! was running, only the latest of each is read; the others are stale.
//! Images are fetched and decoded on a second thread, so a large one never
//! holds a list up, and a roadmap or a search by subject, which take several
//! requests or a model, each on one of its own.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use image::DynamicImage;
use linear::{Change, Comment, Detail, Issue, NewIssue, ProjectChange, Roadmap, Team};

use crate::Filters;
use crate::backend::Backend;
use crate::form::Form;

/// Which of the issues given are about a subject, the closest first, by id
/// with why, or why it cannot say. The program around the screen has it.
pub type Finder =
    Arc<dyn Fn(&str, &[Issue]) -> Result<Vec<(String, String)>, String> + Send + Sync>;

pub(crate) enum Request {
    List {
        source: usize,
        seq: u64,
        filters: Filters,
    },
    Detail {
        source: usize,
        id: String,
    },
    Team {
        source: usize,
    },
    Roadmap {
        source: usize,
    },
    /// Look through every issue for those about `subject`.
    Related {
        source: usize,
        seq: u64,
        subject: String,
        finder: Finder,
    },
    /// Make `change` to the project `project`, by id.
    UpdateProject {
        source: usize,
        project: String,
        change: ProjectChange,
    },
    /// Change the issue, which looked like `before` until it was changed on
    /// screen, in `form` when it was written in one.
    Update {
        source: usize,
        before: Box<Issue>,
        change: Box<Change>,
        form: Option<Box<Form>>,
    },
    /// Make one change to many issues, which looked like `before` until
    /// they were changed on screen.
    UpdateMany {
        source: usize,
        before: Vec<Issue>,
        change: Box<Change>,
    },
    Comment {
        source: usize,
        issue: Box<Issue>,
        body: String,
    },
    /// Fetch and decode the image at `url`.
    Image {
        source: usize,
        url: String,
    },
    /// Create `new`, written in `form`, which opens again if it is refused.
    Create {
        source: usize,
        new: Box<NewIssue>,
        form: Box<Form>,
    },
}

impl Request {
    /// A request a later one of its kind makes stale.
    fn kind(&self) -> Option<u8> {
        match self {
            Request::List { .. } => Some(0),
            Request::Detail { .. } => Some(1),
            Request::Team { .. }
            | Request::Roadmap { .. }
            | Request::Related { .. }
            | Request::UpdateProject { .. }
            | Request::Image { .. }
            | Request::Update { .. }
            | Request::UpdateMany { .. }
            | Request::Comment { .. }
            | Request::Create { .. } => None,
        }
    }
}

pub(crate) enum Reply {
    List {
        source: usize,
        seq: u64,
        result: Result<Vec<Issue>, String>,
    },
    Detail {
        source: usize,
        id: String,
        result: Result<Box<Detail>, String>,
    },
    Team {
        source: usize,
        result: Result<Option<Arc<Team>>, String>,
    },
    Roadmap {
        source: usize,
        result: Result<Option<Roadmap>, String>,
    },
    /// The issues about the subject, the closest first, each with why.
    Related {
        source: usize,
        seq: u64,
        result: Result<Vec<(Issue, String)>, String>,
    },
    /// Whether a project took the change made to it.
    ProjectUpdated {
        source: usize,
        result: Result<(), String>,
    },
    Updated {
        source: usize,
        before: Box<Issue>,
        form: Option<Box<Form>>,
        result: Result<Box<Issue>, String>,
    },
    /// The issues as they now are, or those changed before it stopped short
    /// and why.
    UpdatedMany {
        source: usize,
        before: Vec<Issue>,
        result: Result<Vec<Issue>, (Vec<Issue>, String)>,
    },
    Created {
        source: usize,
        form: Box<Form>,
        result: Result<Box<Issue>, String>,
    },
    Commented {
        source: usize,
        /// The issue's id, such as `END-123`.
        id: String,
        body: String,
        result: Result<Comment, String>,
    },
    Image {
        url: String,
        result: Result<Box<DynamicImage>, String>,
    },
}

pub(crate) struct Worker {
    backends: Vec<Arc<dyn Backend>>,
    answers: Sender<Reply>,
    requests: Sender<Request>,
    images: Sender<Request>,
    pub(crate) replies: Receiver<Reply>,
}

/// The issues of `backend` that `finder` says are about `subject`.
fn related(
    backend: &dyn Backend,
    subject: &str,
    finder: &Finder,
) -> Result<Vec<(Issue, String)>, String> {
    let mut issues = backend.every()?;
    if issues.is_empty() {
        return Ok(Vec::new());
    }
    let found = finder(subject, &issues)?;
    // An id the model made up, or gave twice, finds nothing to take.
    Ok(found
        .into_iter()
        .filter_map(|(id, why)| {
            let at = issues.iter().position(|i| i.id == id)?;
            Some((issues.remove(at), why))
        })
        .collect())
}

fn run(backends: &[Arc<dyn Backend>], request: Request) -> Option<Reply> {
    let reply = match request {
        Request::List {
            source,
            seq,
            filters,
        } => Reply::List {
            source,
            seq,
            result: backends.get(source)?.list(&filters),
        },
        Request::Detail { source, id } => Reply::Detail {
            source,
            result: backends.get(source)?.detail(&id).map(Box::new),
            id,
        },
        Request::Team { source } => Reply::Team {
            source,
            result: backends.get(source)?.team(),
        },
        Request::Roadmap { source } => Reply::Roadmap {
            source,
            result: backends.get(source)?.roadmap(),
        },
        Request::Related {
            source,
            seq,
            subject,
            finder,
        } => Reply::Related {
            source,
            seq,
            result: related(&**backends.get(source)?, &subject, &finder),
        },
        Request::UpdateProject {
            source,
            project,
            change,
        } => Reply::ProjectUpdated {
            source,
            result: backends.get(source)?.update_project(&project, &change),
        },
        Request::Update {
            source,
            before,
            change,
            form,
        } => Reply::Updated {
            source,
            result: backends.get(source)?.update(&before, &change).map(Box::new),
            before,
            form,
        },
        Request::UpdateMany {
            source,
            before,
            change,
        } => Reply::UpdatedMany {
            source,
            result: backends.get(source)?.update_many(&before, &change),
            before,
        },
        Request::Create { source, new, form } => Reply::Created {
            source,
            result: backends.get(source)?.create(&new).map(Box::new),
            form,
        },
        Request::Comment {
            source,
            issue,
            body,
        } => Reply::Commented {
            source,
            result: backends.get(source)?.comment(&issue, &body),
            id: issue.id,
            body,
        },
        Request::Image { source, url } => Reply::Image {
            result: backends
                .get(source)?
                .fetch(&url)
                .and_then(|bytes| crate::picture::decode(&bytes))
                .map(Box::new),
            url,
        },
    };
    Some(reply)
}

impl Worker {
    pub(crate) fn spawn(backends: Vec<Arc<dyn Backend>>) -> Self {
        let (requests, queue) = mpsc::channel::<Request>();
        let (replies_tx, replies) = mpsc::channel();
        let (images, image_queue) = mpsc::channel::<Request>();
        let image_backends = backends.clone();
        let image_replies = replies_tx.clone();
        let (own, answers) = (backends.clone(), replies_tx.clone());
        thread::spawn(move || {
            while let Ok(request) = image_queue.recv() {
                if let Some(reply) = run(&image_backends, request)
                    && image_replies.send(reply).is_err()
                {
                    return;
                }
            }
        });
        thread::spawn(move || {
            while let Ok(first) = queue.recv() {
                let mut batch = vec![first];
                batch.extend(queue.try_iter());
                let latest = |kind: u8| batch.iter().rposition(|r| r.kind() == Some(kind));
                let (list, detail) = (latest(0), latest(1));
                for (at, request) in batch.into_iter().enumerate() {
                    let is_stale = match request.kind() {
                        Some(0) => Some(at) != list,
                        Some(_) => Some(at) != detail,
                        None => false,
                    };
                    if is_stale {
                        continue;
                    }
                    if let Some(reply) = run(&backends, request)
                        && replies_tx.send(reply).is_err()
                    {
                        return;
                    }
                }
            }
        });
        Worker {
            backends: own,
            answers,
            requests,
            images,
            replies,
        }
    }

    pub(crate) fn send(&self, request: Request) {
        let queue = match request {
            Request::Image { .. } => &self.images,
            Request::Roadmap { .. } | Request::Related { .. } => {
                let (backends, answers) = (self.backends.clone(), self.answers.clone());
                thread::spawn(move || {
                    if let Some(reply) = run(&backends, request) {
                        let _ = answers.send(reply);
                    }
                });
                return;
            }
            _ => &self.requests,
        };
        let _ = queue.send(request);
    }
}

//! Where a team stands: its projects under way and to come, with their dates
//! and how many of their issues are done, and the sprint, Linear's active
//! cycle, with each of its issues.

use serde_json::{Value, json};

use crate::{Client, Error, ErrorKind};

/// Issues one request reads: as many as Linear gives.
const READ: usize = 250;

/// The most requests spent on the projects' issues, or on the sprint's, so a
/// huge team still answers.
const PAGES: usize = 12;

/// What a `RoadIssue` is read from.
const FIELDS: &str = "identifier title priority updatedAt trashed state { name type } \
     assignee { name } project { id }";

/// A team's projects and its sprint.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Roadmap {
    /// Those not completed or canceled.
    pub projects: Vec<RoadProject>,
    /// None between sprints, or for a team that has none.
    pub sprint: Option<Sprint>,
    /// Every status a project can be given, in their order.
    pub statuses: Vec<ProjectStatus>,
}

/// A change to a project. A field left `None` is left alone; a lead of
/// `Some(None)` clears it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectChange {
    pub status_id: Option<String>,
    pub lead_id: Option<Option<String>>,
}

/// A status a project can have, such as `Now` or `Completed`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectStatus {
    pub id: String,
    pub name: String,
    /// As `RoadProject::status_at`.
    pub at: (u8, i64),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoadProject {
    pub id: String,
    pub name: String,
    /// Its status, in the workspace's own words, such as `Now` or `Planned`.
    pub status: String,
    pub status_id: Option<String>,
    /// Where that status comes among the others: those under way, then
    /// planned, then the backlog, each in the workspace's order.
    pub status_at: (u8, i64),
    /// The day it starts, `2026-12-22`.
    pub start: Option<String>,
    /// The day it is due.
    pub target: Option<String>,
    /// The person who leads it, by name and by id.
    pub lead: Option<String>,
    pub lead_id: Option<String>,
    /// Its issues done, and all of them but the canceled ones.
    pub done: usize,
    pub total: usize,
    /// Those not done yet.
    pub open: Vec<RoadIssue>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sprint {
    pub number: u32,
    pub name: Option<String>,
    /// RFC 3339 times.
    pub starts: String,
    pub ends: String,
    /// All but the canceled ones.
    pub issues: Vec<RoadIssue>,
}

/// An issue of a project or of the sprint, as much of it as a row says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoadIssue {
    /// The id people use, such as `END-123`.
    pub id: String,
    pub title: String,
    pub state: String,
    /// Its status's type, as `State::kind`.
    pub kind: String,
    /// As `Issue::priority`.
    pub priority: u8,
    pub assignee: Option<String>,
    /// Its project's id.
    pub project: Option<String>,
    pub updated_at: String,
}

impl RoadIssue {
    pub fn is_done(&self) -> bool {
        self.kind == "completed"
    }

    /// Its status is one of work begun, in review included.
    pub fn is_started(&self) -> bool {
        self.kind == "started"
    }

    /// Linear has no type for review, so its status's name says it.
    pub fn is_in_review(&self) -> bool {
        self.is_started() && self.state.to_lowercase().contains("review")
    }
}

fn is_dropped(kind: &str) -> bool {
    matches!(kind, "canceled" | "duplicate")
}

/// The text at `pointer` in `value`, None when missing or empty.
fn text(value: &Value, pointer: &str) -> Option<String> {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

fn nodes<'a>(value: &'a Value, pointer: &str) -> &'a [Value] {
    value
        .pointer(pointer)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// As `RoadProject::status_at`, of `status`.
fn status_at(status: &Value) -> (u8, i64) {
    let kind = match text(status, "/type").as_deref() {
        Some("started") => 0,
        Some("paused") => 1,
        Some("planned") => 2,
        Some("completed") => 4,
        Some("canceled") => 5,
        _ => 3,
    };
    let position = status
        .pointer("/position")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    // Positions are fractions, once a status is dragged between two others.
    (kind, (position * 1000.0) as i64)
}

/// The team a reply gives, its projects not counted yet and its sprint's
/// issues not read.
fn roadmap_in(data: &Value, key: &str) -> Result<Roadmap, Error> {
    let team = data
        .pointer("/teams/nodes/0")
        .ok_or_else(|| Error::new(ErrorKind::NotFound, format!("no team {key}")))?;
    let projects = nodes(team, "/projects/nodes")
        .iter()
        .filter_map(|project| {
            Some(RoadProject {
                id: text(project, "/id")?,
                name: text(project, "/name").unwrap_or_default(),
                start: text(project, "/startDate"),
                target: text(project, "/targetDate"),
                lead: text(project, "/lead/name"),
                lead_id: text(project, "/lead/id"),
                status: text(project, "/status/name").unwrap_or_default(),
                status_id: text(project, "/status/id"),
                status_at: project.get("status").map_or((3, 0), status_at),
                ..RoadProject::default()
            })
        })
        .collect();
    let sprint = team
        .get("activeCycle")
        .filter(|cycle| !cycle.is_null())
        .map(|cycle| Sprint {
            // Linear sends the number as a float; it is always whole.
            number: cycle.get("number").and_then(Value::as_f64).unwrap_or(0.0) as u32,
            name: text(cycle, "/name"),
            starts: text(cycle, "/startsAt").unwrap_or_default(),
            ends: text(cycle, "/endsAt").unwrap_or_default(),
            issues: Vec::new(),
        });
    let mut statuses: Vec<ProjectStatus> = nodes(data, "/projectStatuses/nodes")
        .iter()
        .filter_map(|status| {
            Some(ProjectStatus {
                id: text(status, "/id")?,
                name: text(status, "/name").unwrap_or_default(),
                at: status_at(status),
            })
        })
        .collect();
    statuses.sort_by_key(|status| status.at);
    Ok(Roadmap {
        projects,
        sprint,
        statuses,
    })
}

/// A page of issues, the canceled and the deleted left out.
fn road_issues(data: &Value) -> Vec<RoadIssue> {
    nodes(data, "/issues/nodes")
        .iter()
        .filter(|issue| issue.get("trashed").and_then(Value::as_bool) != Some(true))
        .map(|issue| RoadIssue {
            id: text(issue, "/identifier").unwrap_or_default(),
            title: text(issue, "/title").unwrap_or_default(),
            state: text(issue, "/state/name").unwrap_or_default(),
            kind: text(issue, "/state/type").unwrap_or_default(),
            // Linear sends it as a float; it is 0 to 4.
            priority: issue.get("priority").and_then(Value::as_f64).unwrap_or(0.0) as u8,
            assignee: text(issue, "/assignee/name"),
            project: text(issue, "/project/id"),
            updated_at: text(issue, "/updatedAt").unwrap_or_default(),
        })
        .filter(|issue| !is_dropped(&issue.kind))
        .collect()
}

/// Adds a page of issues to the projects they are in: to how many are done,
/// and in all, and to those still open.
fn add(data: &Value, projects: &mut [RoadProject]) {
    for issue in road_issues(data) {
        let Some(project) = projects
            .iter_mut()
            .find(|p| Some(&p.id) == issue.project.as_ref())
        else {
            continue;
        };
        project.total += 1;
        if issue.is_done() {
            project.done += 1;
        } else {
            project.open.push(issue);
        }
    }
}

impl Client {
    /// Where the team with key `key` stands.
    pub fn roadmap(&self, key: &str) -> Result<Roadmap, Error> {
        let query = "query($key: String!) { \
            teams(first: 1, filter: { key: { eqIgnoreCase: $key } }) { nodes { \
              projects(first: 100, filter: { status: { type: { nin: [\"completed\", \"canceled\"] } } }) { \
                nodes { id name startDate targetDate lead { id name } \
                  status { id name type position } } } \
              activeCycle { id number name startsAt endsAt } } } \
            projectStatuses { nodes { id name type position } } }";
        let data = self.query(query, json!({ "key": key }))?;
        let mut roadmap = roadmap_in(&data, key)?;
        self.read_projects(&mut roadmap.projects)?;
        let cycle = text(&data, "/teams/nodes/0/activeCycle/id");
        if let (Some(sprint), Some(cycle)) = (&mut roadmap.sprint, cycle) {
            self.each_page(
                json!({ "cycle": { "id": { "eq": cycle } } }),
                FIELDS,
                false,
                |page| sprint.issues.extend(road_issues(page)),
            )?;
        }
        Ok(roadmap)
    }

    /// Makes `change` to project `project`, by id.
    pub fn update_project(&self, project: &str, change: &ProjectChange) -> Result<(), Error> {
        let query = "mutation($id: String!, $input: ProjectUpdateInput!) { \
            projectUpdate(id: $id, input: $input) { success } }";
        let mut input = serde_json::Map::new();
        if let Some(status) = &change.status_id {
            input.insert("statusId".into(), json!(status));
        }
        if let Some(lead) = &change.lead_id {
            input.insert("leadId".into(), json!(lead));
        }
        let data = self.query(query, json!({ "id": project, "input": input }))?;
        crate::succeeded(&data, "/projectUpdate/success", project)
    }

    /// Hands `take` every page of the issues `filter` asks for, each issue
    /// with `fields`, the archived ones too when `has_archived`.
    fn each_page(
        &self,
        filter: Value,
        fields: &str,
        has_archived: bool,
        mut take: impl FnMut(&Value),
    ) -> Result<(), Error> {
        let query = format!(
            "query($filter: IssueFilter, $first: Int, $after: String, $archived: Boolean) {{ \
             issues(filter: $filter, first: $first, after: $after, includeArchived: $archived) {{ \
             nodes {{ {fields} }} pageInfo {{ hasNextPage endCursor }} }} }}"
        );
        let mut after: Option<String> = None;
        for _ in 0..PAGES {
            let data = self.query(
                &query,
                json!({ "filter": filter, "first": READ, "after": after, "archived": has_archived }),
            )?;
            take(&data);
            after = next_page(&data);
            if after.is_none() {
                break;
            }
        }
        Ok(())
    }

    /// Reads the issues of `projects` into them. As one list of issues rather
    /// than a list in each project, which Linear prices past its limit.
    /// Archived ones count: Linear archives the done.
    fn read_projects(&self, projects: &mut [RoadProject]) -> Result<(), Error> {
        if projects.is_empty() {
            return Ok(());
        }
        let ids: Vec<&str> = projects.iter().map(|p| p.id.as_str()).collect();
        let filter = json!({ "project": { "id": { "in": ids } } });
        self.each_page(filter, FIELDS, true, |page| add(page, projects))
    }
}

/// Where the next page of a reply's issues starts, None on the last.
pub(crate) fn next_page(data: &Value) -> Option<String> {
    let has_next = data.pointer("/issues/pageInfo/hasNextPage") == Some(&Value::Bool(true));
    has_next
        .then(|| text(data, "/issues/pageInfo/endCursor"))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_dates_the_sprint_and_leaves_canceled_issues_out() {
        let data = json!({ "teams": { "nodes": [{
            "projects": { "nodes": [
                { "id": "p1", "name": "Checkout", "startDate": "2026-12-15", "targetDate": "2027-01-30",
                  "lead": { "id": "u1", "name": "Zoe Hart" },
                  "status": { "id": "s1", "name": "Now", "type": "started", "position": 2.5 } },
                { "id": "p2", "name": "Search", "startDate": null, "targetDate": null,
                  "status": { "name": "Later", "type": "backlog", "position": 0 } } ] },
            "activeCycle": { "number": 14.0, "name": null,
                "startsAt": "2026-12-15T00:00:00.000Z",
                "endsAt": "2026-12-29T00:00:00.000Z" } }] },
            "projectStatuses": { "nodes": [
                { "id": "s3", "name": "Done", "type": "completed", "position": 0 },
                { "id": "s2", "name": "Later", "type": "backlog", "position": 0 },
                { "id": "s1", "name": "Now", "type": "started", "position": 2.5 } ] } });
        let read = roadmap_in(&data, "END").unwrap();
        assert_eq!(read.projects[0].target.as_deref(), Some("2027-01-30"));
        assert_eq!(read.projects[0].lead.as_deref(), Some("Zoe Hart"));
        assert_eq!(read.projects[0].lead_id.as_deref(), Some("u1"));
        assert_eq!(read.projects[1].lead, None);
        assert_eq!(read.projects[1].start, None);
        let order: Vec<&str> = read.statuses.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            order,
            ["Now", "Later", "Done"],
            "under way first, done last"
        );
        let statuses: Vec<_> = read
            .projects
            .iter()
            .map(|p| (p.status.as_str(), p.status_at))
            .collect();
        assert_eq!(statuses, [("Now", (0, 2500)), ("Later", (3, 0))]);
        assert_eq!(read.sprint.unwrap().number, 14);
        let page = json!({ "issues": { "nodes": [
            { "identifier": "END-1", "title": "One", "updatedAt": "2026-12-20T00:00:00Z",
              "state": { "name": "In Review", "type": "started" }, "assignee": { "name": "Zoe" } },
            { "identifier": "END-2", "title": "Two", "updatedAt": "2026-12-20T00:00:00Z",
              "state": { "name": "Canceled", "type": "canceled" }, "assignee": null } ] } });
        let issues = road_issues(&page);
        let ids: Vec<&str> = issues.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["END-1"]);
        assert!(issues[0].is_in_review());

        let none = json!({ "teams": { "nodes": [{ "activeCycle": null }] } });
        assert_eq!(roadmap_in(&none, "END"), Ok(Roadmap::default()));
        let missing = roadmap_in(&json!({ "teams": { "nodes": [] } }), "END").unwrap_err();
        assert_eq!(missing.kind, ErrorKind::NotFound);
    }

    #[test]
    fn a_projects_issues_add_up_over_pages_without_canceled_or_deleted_ones() {
        let issue = |id: &str, project: &str, kind: &str, trashed: bool| {
            json!({ "identifier": id, "trashed": trashed, "priority": 2.0,
            "project": { "id": project }, "state": { "type": kind } })
        };
        let page = |issues: Vec<Value>| json!({ "issues": { "nodes": issues } });
        let named = |id: &str| RoadProject {
            id: id.into(),
            ..RoadProject::default()
        };
        let mut projects = [named("p1"), named("p2")];
        let first = page(vec![
            issue("END-1", "p1", "completed", false),
            issue("END-2", "p1", "started", false),
            issue("END-3", "p1", "canceled", false),
        ]);
        let second = page(vec![
            issue("END-4", "p1", "completed", false),
            issue("END-5", "p1", "completed", true),
            issue("END-6", "p2", "backlog", false),
        ]);
        add(&first, &mut projects);
        add(&second, &mut projects);
        let [one, two] = projects;
        assert_eq!((one.done, one.total), (2, 3));
        assert_eq!((two.done, two.total), (0, 1));
        assert_eq!(
            (one.open[0].id.as_str(), one.open[0].priority),
            ("END-2", 2)
        );
        assert_eq!(two.open[0].id, "END-6");
    }

    #[test]
    fn a_reply_says_where_its_next_page_starts() {
        let page = |has_next: bool| {
            json!({ "issues": { "pageInfo": {
            "hasNextPage": has_next, "endCursor": "c1" } } })
        };
        assert_eq!(next_page(&page(true)).as_deref(), Some("c1"));
        assert_eq!(next_page(&page(false)), None);
    }
}

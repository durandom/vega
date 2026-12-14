use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Terminals,
    Attention,
    Notes,
    Machines,
}
impl View {
    pub const ALL: [Self; 4] = [
        Self::Terminals,
        Self::Attention,
        Self::Notes,
        Self::Machines,
    ];
    pub fn title(self) -> &'static str {
        match self {
            Self::Terminals => "Terminals",
            Self::Attention => "Attention",
            Self::Notes => "Notes",
            Self::Machines => "Machines",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Inventory,
    Attention,
    Notes,
    Machines,
    Health,
}
impl Section {
    fn index(self) -> usize {
        self as usize
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub cells: Vec<String>,
}

pub struct Model {
    pub connected: bool,
    pub sections: [Value; 5],
    pub errors: [String; 5],
    pub view: View,
    pub selected: usize,
    pub filter: String,
    pub editing: bool,
    pub status: String,
}
impl Default for Model {
    fn default() -> Self {
        Self {
            connected: false,
            sections: Default::default(),
            errors: Default::default(),
            view: View::Terminals,
            selected: 0,
            filter: String::new(),
            editing: false,
            status: "vegad not reachable; connecting".into(),
        }
    }
}
impl Model {
    pub fn replace(&mut self, section: Section, value: Value) -> bool {
        let i = section.index();
        if self.sections[i] == value && self.errors[i].is_empty() {
            return false;
        }
        self.sections[i] = value;
        self.errors[i].clear();
        self.clamp();
        true
    }
    pub fn failed(&mut self, section: Section, message: String) -> bool {
        let i = section.index();
        let changed = self.errors[i] != message || !self.sections[i].is_null();
        self.sections[i] = Value::Null;
        self.errors[i] = message;
        self.clamp();
        changed
    }
    pub fn disconnected(&mut self) -> bool {
        let changed = self.connected || self.status != "vegad not reachable; retrying (q quits)";
        self.connected = false;
        self.sections = Default::default();
        self.errors = Default::default();
        self.status = "vegad not reachable; retrying (q quits)".into();
        self.selected = 0;
        changed
    }
    pub fn switch(&mut self, view: View) {
        self.view = view;
        self.selected = 0;
    }
    pub fn clamp(&mut self) {
        self.selected = self.selected.min(self.rows().len().saturating_sub(1));
    }
    pub fn rows(&self) -> Vec<Row> {
        let s = &self.sections;
        let mut rows: Vec<_> = match self.view {
            View::Terminals => array(&s[0]["terminals"])
                .filter(|t| t["id"]["machine"].is_null())
                .map(|t| {
                    let id = address(&t["id"]);
                    let waiting = array(&s[1]["rows"])
                        .filter(|r| r["machine"] == "")
                        .flat_map(|r| array(&r["waiting_panes"]))
                        .find(|p| {
                            text(&p["pane"]) == id || text(&p["pane"]) == text(&t["id"]["id"])
                        });
                    let wait = waiting.map_or_else(
                        || {
                            if s[1].is_null() {
                                "unknown".into()
                            } else {
                                "-".into()
                            }
                        },
                        |p| {
                            let state = text(&p["attention"]);
                            if state.is_empty() {
                                "waiting".into()
                            } else {
                                state
                            }
                        },
                    );
                    let status = t["agent"]["status"]
                        .as_str()
                        .map(String::from)
                        .unwrap_or_else(|| {
                            if t["state"] == "Live" {
                                "live".into()
                            } else {
                                "finished".into()
                            }
                        });
                    Row {
                        id: id.clone(),
                        cells: vec![
                            id,
                            text(&t["agent"]["kind"]),
                            text(&t["name"]),
                            status,
                            wait,
                        ],
                    }
                })
                .collect(),
            View::Attention => array(&s[1]["rows"])
                .map(|r| Row {
                    id: text(&r["project"]),
                    cells: vec![
                        text(&r["host"]),
                        text(&r["project"]),
                        format!(
                            "decisions={} waiting={} notes={}",
                            number(&r["decisions"]),
                            array(&r["waiting_panes"]).count(),
                            number(&r["notes"])
                        ),
                        array(&r["decision_texts"])
                            .map(|d| text(&d["question"]))
                            .chain(array(&r["waiting_panes"]).map(|p| text(&p["pane"])))
                            .collect::<Vec<_>>()
                            .join("; "),
                    ],
                })
                .collect(),
            View::Notes => array(&s[2]["rows"])
                .map(|r| {
                    let id = format!("{}={}", text(&r["host"]), number(&r["id"]));
                    Row {
                        id: id.clone(),
                        cells: vec![
                            id,
                            if r["unread"] == true {
                                "new".into()
                            } else {
                                "read".into()
                            },
                            text(&r["project"]),
                            text(&r["title"]),
                        ],
                    }
                })
                .collect(),
            View::Machines => array(&s[3]["rows"])
                .map(|r| Row {
                    id: text(&r["name"]),
                    cells: vec![
                        text(&r["name"]),
                        text(&r["label"]),
                        text(&r["mux_backend"]),
                        format!(
                            "{} / vegad {}{}",
                            text(&r["state"]),
                            text(&r["vegad"]),
                            if r["paused"] == true { " / paused" } else { "" }
                        ),
                        text(&r["keychain"]["state"]),
                    ],
                })
                .collect(),
        };
        let needle = self.filter.to_lowercase();
        rows.retain(|r| r.cells.iter().any(|c| c.to_lowercase().contains(&needle)));
        rows
    }
    pub fn health(&self) -> String {
        if !self.connected {
            return "vegad not reachable".into();
        }
        let h = &self.sections[4];
        if h.is_null() {
            return format!("health unavailable: {}", self.errors[4]);
        }
        format!(
            "vegad | broker {} | mux {} | inventory {} ms | loop {} ms | {}",
            text(&h["broker"]),
            text(&h["mux"]),
            number(&h["inventory_age_ms"]),
            number(&h["last_loop_ms"]),
            text(&h["version"])
        )
    }
    pub fn source_status(&self) -> String {
        let i = match self.view {
            View::Terminals => 0,
            View::Attention => 1,
            View::Notes => 2,
            View::Machines => 3,
        };
        if !self.errors[i].is_empty() {
            return format!("unavailable: {}", self.errors[i]);
        }
        let s = &self.sections[i];
        let mut issues = Vec::new();
        if let Some(error) = s["registry_error"].as_str() {
            issues.push(clean(error));
        }
        for error in array(&s["errors"]) {
            issues.push(format!(
                "{}: {}",
                text(&error["source"]),
                text(&error["message"])
            ));
        }
        if let Some(sources) = s["sources"].as_object() {
            for (name, source) in sources {
                if let Some(error) = source["error"].as_str() {
                    issues.push(format!("{}: {}", clean(name), clean(error)));
                }
            }
        }
        issues.join("; ")
    }
}

pub fn clean(value: &str) -> String {
    // Never pass terminal control bytes received from the API into the backend.
    value.chars().filter(|c| !c.is_control()).collect()
}
pub fn text(v: &Value) -> String {
    v.as_str().map(clean).unwrap_or_default()
}
fn number(v: &Value) -> String {
    if v.is_null() {
        "?".into()
    } else {
        v.to_string()
    }
}
fn array(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}
fn address(id: &Value) -> String {
    let backend = text(&id["backend"]);
    let machine = text(&id["machine"]);
    format!(
        "{}:{}{}",
        backend,
        if machine.is_empty() {
            String::new()
        } else {
            format!("{machine}/")
        },
        text(&id["id"])
    )
}

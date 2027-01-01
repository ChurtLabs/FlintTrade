//! The workflow as its file has it.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::{Map, Value};

/// The most OpenAlgo keeps in one workflow.
const MOST_NODES: usize = 500;
const MOST_EDGES: usize = 1000;
/// The most characters of a node shown in a report.
const SHOWN: usize = 300;

const TRIGGERS: &[&str] = &[
    "start",
    "priceAlert",
    "webhookTrigger",
    "orderUpdateTrigger",
];

#[derive(Debug, Deserialize)]
struct Envelope {
    name: String,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
}

/// A box of the workflow.
#[derive(Debug, Clone, Deserialize)]
pub struct Node {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub data: Map<String, Value>,
}

/// A wire of the workflow.
#[derive(Debug, Deserialize)]
struct Edge {
    source: String,
    target: String,
    #[serde(default, rename = "sourceHandle")]
    handle: Option<String>,
}

/// Where a wire leaves a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// Followed whatever the node answered.
    Always,
    Yes,
    No,
}

/// A workflow that OpenAlgo would import.
#[derive(Debug)]
pub struct Flow {
    pub name: String,
    pub nodes: Vec<Node>,
    /// The wires out of each node, in the file's order.
    pub out: Vec<Vec<(Way, usize)>>,
    /// The nodes wired into each node, each once.
    pub into: Vec<Vec<usize>>,
    pub trigger: usize,
}

impl Node {
    /// The words the user gave it.
    pub fn label(&self) -> Option<&str> {
        let label = self.data.get("label")?.as_str()?.trim();
        (!label.is_empty()).then_some(label)
    }

    /// The node on one line.
    pub fn line(&self) -> String {
        let mut line = format!("{} {}", self.kind, self.id);
        for (key, value) in &self.data {
            let text = value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned);
            line.push_str(&format!(", {key}: {text}"));
        }
        let mut line: String = line.chars().filter(|c| !c.is_control()).collect();
        if line.chars().count() > SHOWN {
            line = line.chars().take(SHOWN - 1).collect();
            line.push('…');
        }
        line
    }

    /// Whether wires leave it by its answer.
    pub fn is_question(&self) -> bool {
        matches!(
            self.kind.as_str(),
            "positionCheck"
                | "fundCheck"
                | "priceCondition"
                | "varCondition"
                | "timeWindow"
                | "timeCondition"
        ) || self.is_gate()
    }

    pub fn is_gate(&self) -> bool {
        matches!(self.kind.as_str(), "andGate" | "orGate" | "notGate")
    }
}

impl Flow {
    /// Reads a workflow, or says in plain words why it is not one.
    pub fn read(source: &str) -> Result<Self, String> {
        let value: Value = serde_json::from_str(source.trim_start_matches('\u{feff}'))
            .map_err(|error| format!("This is not a workflow file: {error}."))?;
        let Envelope { name, nodes, edges } = serde_json::from_value(value).map_err(|error| {
            format!(
                "This is not an OpenAlgo Flow workflow, which has a name, nodes and edges: {error}."
            )
        })?;
        if nodes.len() > MOST_NODES || edges.len() > MOST_EDGES {
            return Err("This workflow has more nodes or edges than OpenAlgo allows.".to_owned());
        }
        let mut index = HashMap::new();
        for (at, node) in nodes.iter().enumerate() {
            if index.insert(node.id.as_str(), at).is_some() {
                return Err(format!("Two nodes are called {}.", node.id));
            }
        }
        let mut out = vec![Vec::new(); nodes.len()];
        let mut into: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
        for edge in &edges {
            let (Some(&from), Some(&to)) = (
                index.get(edge.source.as_str()),
                index.get(edge.target.as_str()),
            ) else {
                return Err(format!(
                    "An edge joins {} and {}, and one of them is not there.",
                    edge.source, edge.target
                ));
            };
            let way = match edge.handle.as_deref() {
                None => Way::Always,
                Some("true" | "yes") => Way::Yes,
                Some("false" | "no") => Way::No,
                Some(other) => {
                    return Err(format!(
                        "An edge leaves {} by {other:?}, which is no answer.",
                        edge.source
                    ));
                }
            };
            out[from].push((way, to));
            if !into[to].contains(&from) {
                into[to].push(from);
            }
        }
        let mut triggers = nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| TRIGGERS.contains(&node.kind.as_str()));
        let (Some((trigger, _)), None) = (triggers.next(), triggers.next()) else {
            return Err(
                "A workflow has exactly one trigger, and this file has none or several.".to_owned(),
            );
        };
        let flow = Self {
            name,
            into,
            nodes,
            out,
            trigger,
        };
        if flow.has_circle() {
            return Err("This workflow goes round in a circle, which OpenAlgo refuses.".to_owned());
        }
        Ok(flow)
    }

    fn has_circle(&self) -> bool {
        // Nodes with nothing wired in are taken away until none is left.
        let mut left = vec![0_usize; self.nodes.len()];
        for (_, to) in self.out.iter().flatten() {
            left[*to] += 1;
        }
        let mut free: Vec<usize> = (0..left.len()).filter(|at| left[*at] == 0).collect();
        let mut taken = 0;
        while let Some(at) = free.pop() {
            taken += 1;
            for (_, to) in &self.out[at] {
                left[*to] -= 1;
                if left[*to] == 0 {
                    free.push(*to);
                }
            }
        }
        taken < left.len()
    }
}

use std::collections::HashMap;

use crate::error::WorkflowError;
use crate::types::*;
use crate::workflow::Workflow;

/// Fluent builder for constructing workflows by node name.
pub struct WorkflowBuilder {
    name: String,
    nodes: Vec<(String, NodeKind)>,
    edges: Vec<(String, String, Option<String>)>,
}

impl WorkflowBuilder {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            nodes: Vec::new(),
            edges: Vec::new(),
        }
    }

    pub fn node(mut self, name: &str, kind: NodeKind) -> Self {
        self.nodes.push((name.to_string(), kind));
        self
    }

    pub fn edge(mut self, from_name: &str, to_name: &str) -> Self {
        self.edges
            .push((from_name.to_string(), to_name.to_string(), None));
        self
    }

    pub fn conditional_edge(mut self, from_name: &str, to_name: &str, condition: &str) -> Self {
        self.edges.push((
            from_name.to_string(),
            to_name.to_string(),
            Some(condition.to_string()),
        ));
        self
    }

    /// Build the workflow. Auto-detects the entry node (the node with no predecessors).
    pub fn build(self) -> Result<Workflow, WorkflowError> {
        let mut workflow = Workflow::new(&self.name);
        let mut name_to_id: HashMap<String, NodeId> = HashMap::new();

        for (name, kind) in &self.nodes {
            let id = workflow.add_node(name, kind.clone());
            name_to_id.insert(name.clone(), id);
        }

        let mut has_predecessor: std::collections::HashSet<String> =
            std::collections::HashSet::new();

        for (from_name, to_name, condition) in &self.edges {
            let from_id = *name_to_id
                .get(from_name)
                .ok_or_else(|| WorkflowError::NodeNotFound(from_name.clone()))?;
            let to_id = *name_to_id
                .get(to_name)
                .ok_or_else(|| WorkflowError::NodeNotFound(to_name.clone()))?;

            has_predecessor.insert(to_name.clone());

            match condition {
                Some(cond) => workflow.add_conditional_edge(from_id, to_id, cond)?,
                None => workflow.add_edge(from_id, to_id)?,
            }
        }

        // Auto-detect entry: the first node that has no incoming edges.
        let entry_name = self
            .nodes
            .iter()
            .find(|(name, _)| !has_predecessor.contains(name))
            .map(|(name, _)| name.clone())
            .ok_or_else(|| {
                WorkflowError::InvalidGraph("all nodes have predecessors — cannot detect entry".into())
            })?;

        let entry_id = name_to_id[&entry_name];
        workflow.set_entry(entry_id);

        workflow.validate()?;
        Ok(workflow)
    }
}

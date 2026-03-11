use std::collections::{HashMap, VecDeque};

use crate::error::WorkflowError;
use crate::types::*;

/// A workflow definition: a directed acyclic graph of nodes and edges.
#[derive(Debug, Clone)]
pub struct Workflow {
    pub id: WorkflowId,
    pub name: String,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    entry: Option<NodeId>,
    node_index: HashMap<NodeId, usize>,
}

impl Workflow {
    /// Create a new empty workflow.
    pub fn new(name: &str) -> Self {
        Self {
            id: WorkflowId::new(),
            name: name.to_string(),
            nodes: Vec::new(),
            edges: Vec::new(),
            entry: None,
            node_index: HashMap::new(),
        }
    }

    /// Add a node to the workflow and return its id.
    pub fn add_node(&mut self, name: &str, kind: NodeKind) -> NodeId {
        let id = NodeId::new();
        let idx = self.nodes.len();
        self.nodes.push(Node {
            id,
            name: name.to_string(),
            kind,
            metadata: HashMap::new(),
        });
        self.node_index.insert(id, idx);
        id
    }

    /// Add a directed edge between two nodes. Rejects self-loops.
    pub fn add_edge(&mut self, from: NodeId, to: NodeId) -> Result<(), WorkflowError> {
        if from == to {
            return Err(WorkflowError::InvalidGraph(
                "self-loops are not allowed".to_string(),
            ));
        }
        self.ensure_node_exists(from)?;
        self.ensure_node_exists(to)?;
        self.edges.push(Edge {
            from,
            to,
            condition: None,
            label: None,
        });
        Ok(())
    }

    /// Add a conditional edge between two nodes.
    pub fn add_conditional_edge(
        &mut self,
        from: NodeId,
        to: NodeId,
        condition: &str,
    ) -> Result<(), WorkflowError> {
        if from == to {
            return Err(WorkflowError::InvalidGraph(
                "self-loops are not allowed".to_string(),
            ));
        }
        self.ensure_node_exists(from)?;
        self.ensure_node_exists(to)?;
        self.edges.push(Edge {
            from,
            to,
            condition: Some(condition.to_string()),
            label: None,
        });
        Ok(())
    }

    /// Set the entry (start) node of the workflow.
    pub fn set_entry(&mut self, node_id: NodeId) {
        self.entry = Some(node_id);
    }

    /// Return the entry node id if set.
    pub fn entry(&self) -> Option<NodeId> {
        self.entry
    }

    /// Validate the workflow: ensure it has an entry, no cycles, and all edges reference valid nodes.
    pub fn validate(&self) -> Result<(), WorkflowError> {
        if self.entry.is_none() {
            return Err(WorkflowError::InvalidGraph(
                "workflow has no entry node".to_string(),
            ));
        }

        // Check all edges reference valid nodes.
        for edge in &self.edges {
            self.ensure_node_exists(edge.from)?;
            self.ensure_node_exists(edge.to)?;
        }

        // Cycle detection via topological sort (Kahn's algorithm).
        self.detect_cycles()?;

        Ok(())
    }

    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }

    /// Return the direct successor node ids of the given node.
    pub fn successors(&self, node_id: NodeId) -> Vec<NodeId> {
        self.edges
            .iter()
            .filter(|e| e.from == node_id)
            .map(|e| e.to)
            .collect()
    }

    /// Return the direct predecessor node ids of the given node.
    pub fn predecessors(&self, node_id: NodeId) -> Vec<NodeId> {
        self.edges
            .iter()
            .filter(|e| e.to == node_id)
            .map(|e| e.from)
            .collect()
    }

    /// Get a node by its id.
    pub fn get_node(&self, node_id: NodeId) -> Option<&Node> {
        self.node_index.get(&node_id).map(|&idx| &self.nodes[idx])
    }

    /// Get a node by name.
    pub fn get_node_by_name(&self, name: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.name == name)
    }

    /// Produce a topological ordering of all node ids.
    pub fn topological_order(&self) -> Result<Vec<NodeId>, WorkflowError> {
        self.topo_sort()
    }

    /// Return the edges originating from a given node.
    pub fn edges_from(&self, node_id: NodeId) -> Vec<&Edge> {
        self.edges.iter().filter(|e| e.from == node_id).collect()
    }

    // ── internal helpers ────────────────────────────────────────────────

    fn ensure_node_exists(&self, node_id: NodeId) -> Result<(), WorkflowError> {
        if self.node_index.contains_key(&node_id) {
            Ok(())
        } else {
            Err(WorkflowError::NodeNotFound(format!("{}", node_id)))
        }
    }

    fn detect_cycles(&self) -> Result<(), WorkflowError> {
        self.topo_sort().map(|_| ())
    }

    fn topo_sort(&self) -> Result<Vec<NodeId>, WorkflowError> {
        let mut in_degree: HashMap<NodeId, usize> = HashMap::new();
        for node in &self.nodes {
            in_degree.insert(node.id, 0);
        }
        for edge in &self.edges {
            *in_degree.entry(edge.to).or_insert(0) += 1;
        }

        let mut queue: VecDeque<NodeId> = in_degree
            .iter()
            .filter(|(_, &deg)| deg == 0)
            .map(|(&id, _)| id)
            .collect();

        let mut order = Vec::new();
        while let Some(id) = queue.pop_front() {
            order.push(id);
            for edge in &self.edges {
                if edge.from == id {
                    if let Some(deg) = in_degree.get_mut(&edge.to) {
                        *deg -= 1;
                        if *deg == 0 {
                            queue.push_back(edge.to);
                        }
                    }
                }
            }
        }

        if order.len() != self.nodes.len() {
            return Err(WorkflowError::CycleDetected);
        }

        Ok(order)
    }
}

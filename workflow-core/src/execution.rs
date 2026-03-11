use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::types::*;

/// Overall status of a workflow execution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum WorkflowStatus {
    Running,
    Completed,
    Failed,
    Paused,
}

/// The final result of a workflow execution.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionResult {
    pub id: ExecutionId,
    pub workflow_id: WorkflowId,
    pub status: WorkflowStatus,
    pub node_results: Vec<NodeResult>,
    pub output: Option<Value>,
    pub total_duration_ms: u64,
}

/// Mutable state tracked during execution.
#[derive(Debug)]
pub struct ExecutionState {
    node_outputs: HashMap<NodeId, Value>,
    node_statuses: HashMap<NodeId, NodeStatus>,
}

impl ExecutionState {
    pub fn new() -> Self {
        Self {
            node_outputs: HashMap::new(),
            node_statuses: HashMap::new(),
        }
    }

    pub fn get_output(&self, node_id: &NodeId) -> Option<&Value> {
        self.node_outputs.get(node_id)
    }

    pub fn set_output(&mut self, node_id: NodeId, value: Value) {
        self.node_outputs.insert(node_id, value);
    }

    pub fn get_status(&self, node_id: &NodeId) -> Option<&NodeStatus> {
        self.node_statuses.get(node_id)
    }

    pub fn set_status(&mut self, node_id: NodeId, status: NodeStatus) {
        self.node_statuses.insert(node_id, status);
    }

    /// True if a node has reached a terminal status.
    pub fn is_complete(&self, node_id: &NodeId) -> bool {
        matches!(
            self.node_statuses.get(node_id),
            Some(NodeStatus::Completed | NodeStatus::Failed(_) | NodeStatus::Skipped)
        )
    }

    /// Return ids of all nodes that failed.
    pub fn failed_nodes(&self) -> Vec<NodeId> {
        self.node_statuses
            .iter()
            .filter(|(_, s)| matches!(s, NodeStatus::Failed(_)))
            .map(|(&id, _)| id)
            .collect()
    }
}

impl Default for ExecutionState {
    fn default() -> Self {
        Self::new()
    }
}

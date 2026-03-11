use std::time::Instant;

use log::{debug, info, warn};
use serde_json::{json, Value};

use crate::error::WorkflowError;
use crate::execution::*;
use crate::types::*;
use crate::workflow::Workflow;

/// Trait for executing a single node. Users provide implementations for agent
/// calls, tool invocations, etc.
pub trait NodeExecutor: Send + Sync {
    fn execute(&self, node: &Node, input: Value) -> Result<Value, WorkflowError>;
}

/// Trait for evaluating condition expressions against a context value.
pub trait ConditionEvaluator: Send + Sync {
    fn evaluate(&self, expression: &str, context: &Value) -> Result<bool, WorkflowError>;
}

/// A simple condition evaluator that supports basic JSON path equality checks
/// of the form `path.to.field == value`.
pub struct SimpleConditionEvaluator;

impl SimpleConditionEvaluator {
    fn resolve_path<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
        let mut current = root;
        for segment in path.split('.') {
            current = current.get(segment)?;
        }
        Some(current)
    }
}

impl ConditionEvaluator for SimpleConditionEvaluator {
    fn evaluate(&self, expression: &str, context: &Value) -> Result<bool, WorkflowError> {
        // Supports: `path == value`, `path != value`, bare `path` (truthy check).
        if let Some((lhs, rhs)) = expression.split_once("==") {
            let lhs = lhs.trim();
            let rhs = rhs.trim();
            let resolved = Self::resolve_path(context, lhs);
            let rhs_val = parse_literal(rhs);
            Ok(resolved == Some(&rhs_val))
        } else if let Some((lhs, rhs)) = expression.split_once("!=") {
            let lhs = lhs.trim();
            let rhs = rhs.trim();
            let resolved = Self::resolve_path(context, lhs);
            let rhs_val = parse_literal(rhs);
            Ok(resolved != Some(&rhs_val))
        } else {
            // Bare path — truthy check.
            let resolved = Self::resolve_path(context, expression.trim());
            Ok(match resolved {
                Some(Value::Bool(b)) => *b,
                Some(Value::Null) => false,
                Some(_) => true,
                None => false,
            })
        }
    }
}

/// Parse a literal string into a `serde_json::Value`.
fn parse_literal(s: &str) -> Value {
    if s == "true" {
        Value::Bool(true)
    } else if s == "false" {
        Value::Bool(false)
    } else if s == "null" {
        Value::Null
    } else if let Ok(n) = s.parse::<i64>() {
        Value::Number(n.into())
    } else if let Ok(n) = s.parse::<f64>() {
        serde_json::Number::from_f64(n)
            .map(Value::Number)
            .unwrap_or(Value::String(s.to_string()))
    } else {
        // Strip surrounding quotes if present.
        let trimmed = s.trim_matches('"').trim_matches('\'');
        Value::String(trimmed.to_string())
    }
}

/// The main workflow execution engine.
pub struct WorkflowEngine {
    executor: Box<dyn NodeExecutor>,
    condition_evaluator: Box<dyn ConditionEvaluator>,
}

impl WorkflowEngine {
    /// Create an engine with the given node executor and a default condition evaluator.
    pub fn new(executor: Box<dyn NodeExecutor>) -> Self {
        Self {
            executor,
            condition_evaluator: Box::new(SimpleConditionEvaluator),
        }
    }

    /// Replace the condition evaluator.
    pub fn with_condition_evaluator(mut self, eval: Box<dyn ConditionEvaluator>) -> Self {
        self.condition_evaluator = eval;
        self
    }

    /// Run the entire workflow from its entry node.
    pub fn run(
        &self,
        workflow: &Workflow,
        input: Value,
    ) -> Result<ExecutionResult, WorkflowError> {
        workflow.validate()?;
        let entry = workflow
            .entry()
            .ok_or_else(|| WorkflowError::InvalidGraph("no entry node".into()))?;
        self.execute_from(workflow, entry, input)
    }

    /// Run the workflow starting from a specific node, useful for resumption.
    pub fn run_from(
        &self,
        workflow: &Workflow,
        node_id: NodeId,
        input: Value,
    ) -> Result<ExecutionResult, WorkflowError> {
        workflow.validate()?;
        if workflow.get_node(node_id).is_none() {
            return Err(WorkflowError::NodeNotFound(format!("{}", node_id)));
        }
        self.execute_from(workflow, node_id, input)
    }

    // ── core execution logic ────────────────────────────────────────────

    fn execute_from(
        &self,
        workflow: &Workflow,
        start: NodeId,
        input: Value,
    ) -> Result<ExecutionResult, WorkflowError> {
        let overall_start = Instant::now();
        let mut state = ExecutionState::new();
        let mut node_results: Vec<NodeResult> = Vec::new();

        // Get topological order, then only keep nodes reachable from `start`.
        let topo = workflow.topological_order()?;
        let reachable = self.reachable_from(workflow, start);
        let ordered: Vec<NodeId> = topo.into_iter().filter(|id| reachable.contains(id)).collect();

        // Seed the entry node with the workflow input.
        state.set_output(start, input);

        let mut has_failure = false;

        for node_id in &ordered {
            let node = workflow
                .get_node(*node_id)
                .ok_or_else(|| WorkflowError::NodeNotFound(format!("{}", node_id)))?;

            // If any predecessor failed or was skipped, skip this node.
            let preds = workflow.predecessors(*node_id);
            let should_skip = !preds.is_empty()
                && preds.iter().any(|p| {
                    matches!(
                        state.get_status(p),
                        Some(NodeStatus::Failed(_) | NodeStatus::Skipped)
                    )
                });

            if should_skip {
                debug!("Skipping node '{}' due to failed/skipped predecessor", node.name);
                state.set_status(*node_id, NodeStatus::Skipped);
                node_results.push(NodeResult {
                    node_id: *node_id,
                    status: NodeStatus::Skipped,
                    output: None,
                    duration_ms: 0,
                    error: None,
                });
                continue;
            }

            // Gather input for this node.
            let node_input = self.gather_input(workflow, *node_id, &state);

            // Check conditional edges from predecessors — if this node is reached
            // only via conditional edges that evaluate to false, skip it.
            if !preds.is_empty() && self.should_skip_conditional(workflow, *node_id, &state)? {
                debug!("Skipping node '{}' — condition not met", node.name);
                state.set_status(*node_id, NodeStatus::Skipped);
                node_results.push(NodeResult {
                    node_id: *node_id,
                    status: NodeStatus::Skipped,
                    output: None,
                    duration_ms: 0,
                    error: None,
                });
                continue;
            }

            info!("Executing node '{}'", node.name);
            state.set_status(*node_id, NodeStatus::Running);
            let start_time = Instant::now();

            let result = match &node.kind {
                NodeKind::Condition { expression } => {
                    self.execute_condition(expression, &node_input)
                }
                NodeKind::FanOut { .. } => {
                    // FanOut simply passes its input through.
                    Ok(node_input.clone())
                }
                NodeKind::FanIn { merge_strategy } => {
                    self.execute_fan_in(workflow, *node_id, merge_strategy, &state)
                }
                _ => self.executor.execute(node, node_input.clone()),
            };

            let elapsed = start_time.elapsed().as_millis() as u64;

            match result {
                Ok(output) => {
                    state.set_output(*node_id, output.clone());
                    state.set_status(*node_id, NodeStatus::Completed);
                    node_results.push(NodeResult {
                        node_id: *node_id,
                        status: NodeStatus::Completed,
                        output: Some(output),
                        duration_ms: elapsed,
                        error: None,
                    });
                }
                Err(e) => {
                    let msg = e.to_string();
                    warn!("Node '{}' failed: {}", node.name, msg);
                    state.set_status(*node_id, NodeStatus::Failed(msg.clone()));
                    has_failure = true;
                    node_results.push(NodeResult {
                        node_id: *node_id,
                        status: NodeStatus::Failed(msg.clone()),
                        output: None,
                        duration_ms: elapsed,
                        error: Some(msg),
                    });
                }
            }
        }

        // The output is taken from the last completed node in topo order.
        let final_output = ordered
            .iter()
            .rev()
            .find_map(|id| {
                if state.get_status(id) == Some(&NodeStatus::Completed) {
                    state.get_output(id).cloned()
                } else {
                    None
                }
            });

        let total_duration_ms = overall_start.elapsed().as_millis() as u64;

        Ok(ExecutionResult {
            id: ExecutionId::new(),
            workflow_id: workflow.id,
            status: if has_failure {
                WorkflowStatus::Failed
            } else {
                WorkflowStatus::Completed
            },
            node_results,
            output: final_output,
            total_duration_ms,
        })
    }

    /// Gather input for a node from its predecessors' outputs.
    fn gather_input(&self, workflow: &Workflow, node_id: NodeId, state: &ExecutionState) -> Value {
        let preds = workflow.predecessors(node_id);
        if preds.is_empty() {
            // Entry node — its output was pre-seeded.
            state.get_output(&node_id).cloned().unwrap_or(Value::Null)
        } else {
            let completed_outputs: Vec<&Value> = preds
                .iter()
                .filter_map(|p| state.get_output(p))
                .collect();
            match completed_outputs.len() {
                0 => Value::Null,
                1 => completed_outputs[0].clone(),
                _ => Value::Array(completed_outputs.into_iter().cloned().collect()),
            }
        }
    }

    /// Execute a condition node — returns a JSON object with `{ "result": bool }`.
    fn execute_condition(&self, expression: &str, input: &Value) -> Result<Value, WorkflowError> {
        let result = self.condition_evaluator.evaluate(expression, input)?;
        Ok(json!({ "result": result }))
    }

    /// FanIn: merge predecessor outputs according to the merge strategy.
    fn execute_fan_in(
        &self,
        workflow: &Workflow,
        node_id: NodeId,
        strategy: &MergeStrategy,
        state: &ExecutionState,
    ) -> Result<Value, WorkflowError> {
        let preds = workflow.predecessors(node_id);
        let completed: Vec<Value> = preds
            .iter()
            .filter_map(|p| {
                if state.get_status(p) == Some(&NodeStatus::Completed) {
                    state.get_output(p).cloned()
                } else {
                    None
                }
            })
            .collect();

        match strategy {
            MergeStrategy::WaitAll => {
                if completed.len() != preds.len() {
                    return Err(WorkflowError::MergeError(
                        "not all predecessors completed".into(),
                    ));
                }
                Ok(Value::Array(completed))
            }
            MergeStrategy::WaitAny => {
                if completed.is_empty() {
                    return Err(WorkflowError::MergeError(
                        "no predecessor completed".into(),
                    ));
                }
                Ok(Value::Array(vec![completed[0].clone()]))
            }
            MergeStrategy::WaitN(n) => {
                if completed.len() < *n {
                    return Err(WorkflowError::MergeError(format!(
                        "need {} completions, got {}",
                        n,
                        completed.len()
                    )));
                }
                Ok(Value::Array(completed.into_iter().take(*n).collect()))
            }
        }
    }

    /// Determine whether a node should be skipped because all incoming edges
    /// are conditional and none of their conditions are met.
    fn should_skip_conditional(
        &self,
        workflow: &Workflow,
        node_id: NodeId,
        state: &ExecutionState,
    ) -> Result<bool, WorkflowError> {
        let incoming: Vec<&crate::types::Edge> = workflow
            .edges()
            .iter()
            .filter(|e| e.to == node_id)
            .collect();

        // If any incoming edge is unconditional, don't skip.
        if incoming.iter().any(|e| e.condition.is_none()) {
            return Ok(false);
        }

        // All incoming edges are conditional — check if at least one is true.
        for edge in &incoming {
            if let Some(cond) = &edge.condition {
                let ctx = state.get_output(&edge.from).cloned().unwrap_or(Value::Null);
                if self.condition_evaluator.evaluate(cond, &ctx)? {
                    return Ok(false); // At least one condition met.
                }
            }
        }

        Ok(true) // All conditions false — skip.
    }

    /// Compute the set of node ids reachable from a starting node via BFS.
    fn reachable_from(&self, workflow: &Workflow, start: NodeId) -> std::collections::HashSet<NodeId> {
        let mut visited = std::collections::HashSet::new();
        let mut queue = std::collections::VecDeque::new();
        queue.push_back(start);
        visited.insert(start);
        while let Some(id) = queue.pop_front() {
            for succ in workflow.successors(id) {
                if visited.insert(succ) {
                    queue.push_back(succ);
                }
            }
        }
        visited
    }
}

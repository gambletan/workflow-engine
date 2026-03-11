use thiserror::Error;

/// Errors that can occur during workflow construction or execution.
#[derive(Debug, Error)]
pub enum WorkflowError {
    #[error("invalid graph: {0}")]
    InvalidGraph(String),

    #[error("cycle detected in workflow graph")]
    CycleDetected,

    #[error("node not found: {0}")]
    NodeNotFound(String),

    #[error("execution failed at node `{node}`: {reason}")]
    ExecutionFailed { node: String, reason: String },

    #[error("condition error: {0}")]
    ConditionError(String),

    #[error("merge error: {0}")]
    MergeError(String),

    #[error("invalid input: {0}")]
    InvalidInput(String),
}

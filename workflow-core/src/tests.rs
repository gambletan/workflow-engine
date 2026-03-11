use serde_json::{json, Value};

use crate::builder::WorkflowBuilder;
use crate::engine::*;
use crate::error::WorkflowError;
use crate::execution::WorkflowStatus;
use crate::types::*;
use crate::workflow::Workflow;

// ── Test executor that echoes inputs with a label ───────────────────────

struct EchoExecutor;

impl NodeExecutor for EchoExecutor {
    fn execute(&self, node: &Node, input: Value) -> Result<Value, WorkflowError> {
        Ok(json!({
            "node": node.name,
            "received": input,
        }))
    }
}

// ── Executor that transforms data to test data flow ─────────────────────

struct TransformExecutor;

impl NodeExecutor for TransformExecutor {
    fn execute(&self, node: &Node, input: Value) -> Result<Value, WorkflowError> {
        match &node.kind {
            NodeKind::Agent { goal } => Ok(json!({
                "agent_output": goal,
                "input_summary": input,
            })),
            NodeKind::Tool { name, args } => Ok(json!({
                "tool": name,
                "args": args,
                "input": input,
            })),
            NodeKind::Transform { expression } => Ok(json!({
                "transform": expression,
                "data": input,
            })),
            NodeKind::SubWorkflow { workflow_id } => Ok(json!({
                "sub_workflow": workflow_id.to_string(),
                "input": input,
            })),
            _ => Ok(input),
        }
    }
}

// ── Executor that fails on nodes named "fail" ───────────────────────────

struct FailingExecutor;

impl NodeExecutor for FailingExecutor {
    fn execute(&self, node: &Node, input: Value) -> Result<Value, WorkflowError> {
        if node.name == "fail" {
            return Err(WorkflowError::ExecutionFailed {
                node: node.name.clone(),
                reason: "intentional failure".into(),
            });
        }
        Ok(json!({ "node": node.name, "input": input }))
    }
}

// ── 1. Linear 3-node pipeline ───────────────────────────────────────────

#[test]
fn test_linear_pipeline() {
    let wf = WorkflowBuilder::new("linear")
        .node("A", NodeKind::Tool { name: "fetch".into(), args: json!({}) })
        .node("B", NodeKind::Agent { goal: "process".into() })
        .node("C", NodeKind::Tool { name: "store".into(), args: json!({}) })
        .edge("A", "B")
        .edge("B", "C")
        .build()
        .unwrap();

    let engine = WorkflowEngine::new(Box::new(EchoExecutor));
    let result = engine.run(&wf, json!({"data": 1})).unwrap();

    assert_eq!(result.status, WorkflowStatus::Completed);
    assert_eq!(result.node_results.len(), 3);
    assert!(result.output.is_some());
}

// ── 2. Conditional branching ────────────────────────────────────────────

#[test]
fn test_conditional_branching() {
    let mut wf = Workflow::new("branching");

    let a = wf.add_node("check", NodeKind::Condition {
        expression: "success == true".into(),
    });
    let b = wf.add_node("on_true", NodeKind::Agent { goal: "handle success".into() });
    let c = wf.add_node("on_false", NodeKind::Agent { goal: "handle failure".into() });

    wf.add_conditional_edge(a, b, "result == true").unwrap();
    wf.add_conditional_edge(a, c, "result == false").unwrap();
    wf.set_entry(a);

    let engine = WorkflowEngine::new(Box::new(EchoExecutor));

    // Input where success == true → condition node outputs { result: true }.
    let result = engine.run(&wf, json!({"success": true})).unwrap();
    assert_eq!(result.status, WorkflowStatus::Completed);

    // The condition node is completed. on_true should run (result == true),
    // on_false should be skipped.
    let on_true_result = result.node_results.iter().find(|r| {
        wf.get_node(r.node_id).map(|n| n.name.as_str()) == Some("on_true")
    }).unwrap();
    let on_false_result = result.node_results.iter().find(|r| {
        wf.get_node(r.node_id).map(|n| n.name.as_str()) == Some("on_false")
    }).unwrap();

    assert_eq!(on_true_result.status, NodeStatus::Completed);
    assert_eq!(on_false_result.status, NodeStatus::Skipped);
}

// ── 3. Fan-out / Fan-in ────────────────────────────────────────────────

#[test]
fn test_fan_out_fan_in() {
    let mut wf = Workflow::new("parallel");

    let source = wf.add_node("source", NodeKind::FanOut { count: Some(3) });
    let w1 = wf.add_node("worker1", NodeKind::Agent { goal: "task1".into() });
    let w2 = wf.add_node("worker2", NodeKind::Agent { goal: "task2".into() });
    let w3 = wf.add_node("worker3", NodeKind::Agent { goal: "task3".into() });
    let collector = wf.add_node("collector", NodeKind::FanIn {
        merge_strategy: MergeStrategy::WaitAll,
    });

    wf.add_edge(source, w1).unwrap();
    wf.add_edge(source, w2).unwrap();
    wf.add_edge(source, w3).unwrap();
    wf.add_edge(w1, collector).unwrap();
    wf.add_edge(w2, collector).unwrap();
    wf.add_edge(w3, collector).unwrap();
    wf.set_entry(source);

    let engine = WorkflowEngine::new(Box::new(EchoExecutor));
    let result = engine.run(&wf, json!({"batch": true})).unwrap();

    assert_eq!(result.status, WorkflowStatus::Completed);
    assert_eq!(result.node_results.len(), 5);

    // Collector output should be an array of 3 worker outputs.
    let collector_result = result.node_results.iter().find(|r| {
        wf.get_node(r.node_id).map(|n| n.name.as_str()) == Some("collector")
    }).unwrap();
    let output = collector_result.output.as_ref().unwrap();
    assert!(output.is_array());
    assert_eq!(output.as_array().unwrap().len(), 3);
}

// ── 4. Cycle detection ─────────────────────────────────────────────────

#[test]
fn test_cycle_detection() {
    let mut wf = Workflow::new("cyclic");

    let a = wf.add_node("A", NodeKind::Agent { goal: "a".into() });
    let b = wf.add_node("B", NodeKind::Agent { goal: "b".into() });
    let c = wf.add_node("C", NodeKind::Agent { goal: "c".into() });

    wf.add_edge(a, b).unwrap();
    wf.add_edge(b, c).unwrap();
    wf.add_edge(c, a).unwrap(); // Creates cycle.
    wf.set_entry(a);

    let err = wf.validate().unwrap_err();
    assert!(matches!(err, WorkflowError::CycleDetected));
}

// ── 5. Data flows between nodes ─────────────────────────────────────────

#[test]
fn test_data_flow() {
    let wf = WorkflowBuilder::new("data-flow")
        .node("fetch", NodeKind::Tool { name: "http".into(), args: json!({"url": "example.com"}) })
        .node("process", NodeKind::Agent { goal: "summarize".into() })
        .edge("fetch", "process")
        .build()
        .unwrap();

    let engine = WorkflowEngine::new(Box::new(TransformExecutor));
    let result = engine.run(&wf, json!({"request": "go"})).unwrap();

    assert_eq!(result.status, WorkflowStatus::Completed);

    // The process node should have received the output of fetch as its input.
    let process_result = result.node_results.iter().find(|r| {
        wf.get_node(r.node_id).map(|n| n.name.as_str()) == Some("process")
    }).unwrap();
    let output = process_result.output.as_ref().unwrap();

    // TransformExecutor wraps agent output as { agent_output, input_summary }.
    // input_summary should contain fetch's output.
    assert_eq!(output["agent_output"], "summarize");
    let input_summary = &output["input_summary"];
    assert_eq!(input_summary["tool"], "http");
}

// ── 6. Node failure handling ────────────────────────────────────────────

#[test]
fn test_node_failure_skips_downstream() {
    let wf = WorkflowBuilder::new("failure")
        .node("start", NodeKind::Agent { goal: "begin".into() })
        .node("fail", NodeKind::Agent { goal: "boom".into() })
        .node("after_fail", NodeKind::Agent { goal: "never reached".into() })
        .edge("start", "fail")
        .edge("fail", "after_fail")
        .build()
        .unwrap();

    let engine = WorkflowEngine::new(Box::new(FailingExecutor));
    let result = engine.run(&wf, json!({})).unwrap();

    assert_eq!(result.status, WorkflowStatus::Failed);

    let fail_result = result.node_results.iter().find(|r| {
        wf.get_node(r.node_id).map(|n| n.name.as_str()) == Some("fail")
    }).unwrap();
    assert!(matches!(fail_result.status, NodeStatus::Failed(_)));

    let after_result = result.node_results.iter().find(|r| {
        wf.get_node(r.node_id).map(|n| n.name.as_str()) == Some("after_fail")
    }).unwrap();
    assert_eq!(after_result.status, NodeStatus::Skipped);
}

// ── 7. Builder API ──────────────────────────────────────────────────────

#[test]
fn test_builder_api() {
    let wf = WorkflowBuilder::new("built")
        .node("a", NodeKind::Tool { name: "t1".into(), args: json!({}) })
        .node("b", NodeKind::Agent { goal: "g1".into() })
        .node("c", NodeKind::Tool { name: "t2".into(), args: json!({}) })
        .edge("a", "b")
        .edge("b", "c")
        .build()
        .unwrap();

    assert_eq!(wf.name, "built");
    assert_eq!(wf.nodes().len(), 3);
    assert_eq!(wf.edges().len(), 2);
    assert!(wf.entry().is_some());

    // Entry should be "a" (no predecessors).
    let entry_node = wf.get_node(wf.entry().unwrap()).unwrap();
    assert_eq!(entry_node.name, "a");
}

// ── 8. Sub-workflow execution ───────────────────────────────────────────

#[test]
fn test_sub_workflow() {
    let sub_id = WorkflowId::new();

    let wf = WorkflowBuilder::new("with-sub")
        .node("prepare", NodeKind::Agent { goal: "prep".into() })
        .node("sub", NodeKind::SubWorkflow { workflow_id: sub_id })
        .node("finish", NodeKind::Agent { goal: "done".into() })
        .edge("prepare", "sub")
        .edge("sub", "finish")
        .build()
        .unwrap();

    let engine = WorkflowEngine::new(Box::new(TransformExecutor));
    let result = engine.run(&wf, json!({"init": true})).unwrap();

    assert_eq!(result.status, WorkflowStatus::Completed);
    assert_eq!(result.node_results.len(), 3);

    let sub_result = result.node_results.iter().find(|r| {
        wf.get_node(r.node_id).map(|n| n.name.as_str()) == Some("sub")
    }).unwrap();
    let output = sub_result.output.as_ref().unwrap();
    assert_eq!(output["sub_workflow"], sub_id.to_string());
}

// ── 9. Resume from specific node ────────────────────────────────────────

#[test]
fn test_resume_from_node() {
    let mut wf = Workflow::new("resumable");

    let a = wf.add_node("A", NodeKind::Agent { goal: "first".into() });
    let b = wf.add_node("B", NodeKind::Agent { goal: "second".into() });
    let c = wf.add_node("C", NodeKind::Agent { goal: "third".into() });

    wf.add_edge(a, b).unwrap();
    wf.add_edge(b, c).unwrap();
    wf.set_entry(a);

    let engine = WorkflowEngine::new(Box::new(EchoExecutor));

    // Resume from B — should only execute B and C, not A.
    let result = engine.run_from(&wf, b, json!({"resumed": true})).unwrap();

    assert_eq!(result.status, WorkflowStatus::Completed);
    assert_eq!(result.node_results.len(), 2);

    let names: Vec<&str> = result
        .node_results
        .iter()
        .map(|r| wf.get_node(r.node_id).unwrap().name.as_str())
        .collect();
    assert!(names.contains(&"B"));
    assert!(names.contains(&"C"));
    assert!(!names.contains(&"A"));
}

// ── Extra: self-loop rejection ──────────────────────────────────────────

#[test]
fn test_self_loop_rejected() {
    let mut wf = Workflow::new("self-loop");
    let a = wf.add_node("A", NodeKind::Agent { goal: "a".into() });
    let err = wf.add_edge(a, a).unwrap_err();
    assert!(matches!(err, WorkflowError::InvalidGraph(_)));
}

// ── Extra: SimpleConditionEvaluator ─────────────────────────────────────

#[test]
fn test_simple_condition_evaluator() {
    let eval = SimpleConditionEvaluator;

    let ctx = json!({"success": true, "count": 42, "name": "test"});

    assert!(eval.evaluate("success == true", &ctx).unwrap());
    assert!(!eval.evaluate("success == false", &ctx).unwrap());
    assert!(eval.evaluate("count == 42", &ctx).unwrap());
    assert!(eval.evaluate("name == \"test\"", &ctx).unwrap());
    assert!(eval.evaluate("success != false", &ctx).unwrap());
    assert!(eval.evaluate("success", &ctx).unwrap());
    assert!(!eval.evaluate("missing", &ctx).unwrap());
}

// ── Extra: builder with conditional edges ───────────────────────────────

#[test]
fn test_builder_conditional_edges() {
    let wf = WorkflowBuilder::new("cond-builder")
        .node("check", NodeKind::Condition { expression: "x > 0".into() })
        .node("yes", NodeKind::Agent { goal: "positive".into() })
        .node("no", NodeKind::Agent { goal: "negative".into() })
        .conditional_edge("check", "yes", "result == true")
        .conditional_edge("check", "no", "result == false")
        .build()
        .unwrap();

    assert_eq!(wf.nodes().len(), 3);
    assert_eq!(wf.edges().len(), 2);
    let entry = wf.get_node(wf.entry().unwrap()).unwrap();
    assert_eq!(entry.name, "check");
}

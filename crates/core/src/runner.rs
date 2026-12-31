use crate::{context, Message, Model, ModelReply, Tool, Session};

/// 继续宿主持有的对话；调用前由宿主追加用户消息。
/// max_turns 限制本次模型调用次数；成功或失败时，已有消息都留在原列表中。
/// budget 在每次模型调用前检查消息；不限制模型输出或工具结果的分配大小。
pub fn run(
    session: &mut Session,
    model: &mut impl Model,
    tools: &mut [Tool],
    max_turns: usize,
    budget: &context::ContextBudget,
) -> Result<(), String> {
    run_with_usage(session, model, tools, max_turns, budget, |_| {})
}

/// 每次成功收到模型回复时通知宿主；后续工具或请求失败不会撤回通知。
pub fn run_with_usage(
    session: &mut Session,
    model: &mut impl Model,
    tools: &mut [Tool],
    max_turns: usize,
    budget: &context::ContextBudget,
    mut on_usage: impl FnMut(Option<crate::TokenUsage>),
) -> Result<(), String> {
    run_with_context(session, model, tools, max_turns, budget, |_, usage| on_usage(usage))
}

/// 宿主跨轮复用 context；修改已有历史、模型或工具时先 reset。
/// 配置 token 预算后同时检查预测输入；字符预算仍然生效。
pub fn run_with_context(
    session: &mut Session,
    model: &mut impl Model,
    tools: &mut [Tool],
    max_turns: usize,
    budget: &context::ContextBudget,
    mut on_usage: impl FnMut(u64, Option<crate::TokenUsage>),
) -> Result<(), String> {
    run_loop(session, model, tools, max_turns, budget, &mut on_usage, None, &crate::CancellationToken::default(), &mut [], &mut |_| Ok(()))
}

pub fn run_stream(
    session: &mut Session, model: &mut impl Model, tools: &mut [Tool], max_turns: usize,
    budget: &context::ContextBudget, mut on_text: impl FnMut(&str),
) -> Result<(), String> {
    run_stream_cancellable(session, model, tools, max_turns, budget, &crate::CancellationToken::default(), &mut on_text)
}

pub fn run_stream_cancellable(
    session: &mut Session, model: &mut impl Model, tools: &mut [Tool], max_turns: usize,
    budget: &context::ContextBudget, cancel: &crate::CancellationToken, mut on_text: impl FnMut(&str),
) -> Result<(), String> {
    run_loop(session, model, tools, max_turns, budget, &mut |_, _| {}, Some(&mut on_text), cancel, &mut [], &mut |_| Ok(()))
}

/// Host loads pinned facts from MemoryStore and supplies a snapshot for this run.
/// Reset usage at boundaries: the prior request may have had different memories.
/// Within a tool loop, usage still uses server measurements plus new messages.
pub fn run_with_memories(
    session: &mut Session, model: &mut impl Model, tools: &mut [Tool], max_turns: usize,
    budget: &context::ContextBudget, memories: &[crate::Memory],
) -> Result<(), String> {
    session.usage.reset();
    let result = run_loop(session, model, tools, max_turns, budget,
        &mut |_, _| {}, None, &crate::CancellationToken::default(), memories, &mut |_| Ok(()));
    session.usage.reset();
    result
}

/// Streaming equivalent of run_with_memories, retaining cancellation support.
pub fn run_stream_cancellable_with_memories(
    session: &mut Session, model: &mut impl Model, tools: &mut [Tool], max_turns: usize,
    budget: &context::ContextBudget, cancel: &crate::CancellationToken,
    memories: &[crate::Memory], mut on_text: impl FnMut(&str),
) -> Result<(), String> {
    session.usage.reset();
    let result = run_loop(session, model, tools, max_turns, budget,
        &mut |_, _| {}, Some(&mut on_text), cancel, memories, &mut |_| Ok(()));
    session.usage.reset();
    result
}

/// SessionManager supplies storage; standalone runner APIs use no-op checkpoints.
pub(crate) fn run_managed(
    session: &mut Session, model: &mut impl Model, tools: &mut [Tool], max_turns: usize,
    budget: &context::ContextBudget, cancel: &crate::CancellationToken,
    memories: Option<&[crate::Memory]>, on_text: Option<&mut dyn FnMut(&str)>,
    checkpoint: &mut dyn FnMut(&Session) -> Result<(), String>,
) -> Result<(), String> {
    if memories.is_some() { session.usage.reset(); }
    let result = run_loop(session, model, tools, max_turns, budget, &mut |_, _| {},
        on_text, cancel, memories.unwrap_or(&[]), checkpoint);
    if memories.is_some() { session.usage.reset(); }
    result
}

fn run_loop(
    session: &mut Session, model: &mut impl Model, tools: &mut [Tool], max_turns: usize,
    budget: &context::ContextBudget, on_usage: &mut dyn FnMut(u64, Option<crate::TokenUsage>),
    mut on_text: Option<&mut dyn FnMut(&str)>,
    cancel: &crate::CancellationToken,
    memories: &[crate::Memory],
    checkpoint: &mut dyn FnMut(&Session) -> Result<(), String>,
) -> Result<(), String> {
    crate::session::check_resolved(&session.messages)?;
    let mut recovered_context_limit = false;
    for _ in 0..max_turns {
        cancel.check()?;
        if session.compaction.is_some() { session.usage.reset(); }
        let history = context::assembled_history(&session.messages, session.compaction.as_ref())?;
        let request = context::with_memories(&history, memories);
        let input = context::assemble(&request, tools);
        let predicted = budget.check(input.messages)
            .and_then(|_| session.usage.check_request(model, input.messages, input.tools));
        let predicted = match predicted {
            Ok(predicted) => predicted,
            Err(error) if error.starts_with("Context character budget exceeded:")
                || error.starts_with("Estimated input token budget exceeded:") => {
                let candidate = match context::compact_with_model(&session.messages, session.compaction.as_ref(), model, &session.usage, budget, cancel) {
                    Ok(candidate) => candidate,
                    Err(reason) if reason == "No completed older turn to compact" => return Err(error),
                    Err(reason) => return Err(reason),
                };
                let reduced = context::assembled_history(&session.messages, Some(&candidate))?;
                let reduced = context::with_memories(&reduced, memories);
                let mut estimate = context::ContextUsage::default();
                estimate.set_input_budget(session.usage.input_budget());
                budget.check(&reduced)?;
                estimate.check_request(model, &reduced, tools)?;
                session.compaction = Some(candidate);
                session.usage.reset();
                checkpoint(session)?;
                continue; // Summary generation consumed one model turn.
            }
            Err(error) => return Err(error),
        };
        let input_count = input.messages.len();
        let mut emitted = false;
        let response = match on_text.as_deref_mut() {
            Some(callback) => model.stream_cancellable(input.messages, input.tools, cancel, &mut |text| {
                if !text.is_empty() { emitted = true; }
                callback(text);
            }),
            None => model.reply(input.messages, input.tools),
        };
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                cancel.check()?;
                if recovered_context_limit || emitted || model.error_kind(&error) != crate::ModelErrorKind::ContextLimit {
                    return Err(error);
                }
                recovered_context_limit = true;
                let candidate = match context::compact_with_model(&session.messages,session.compaction.as_ref(),model,&session.usage,budget,cancel) {
                    Ok(candidate) => candidate,
                    Err(reason) if reason == "No completed older turn to compact" => return Err(error),
                    Err(reason) => return Err(reason),
                };
                let reduced = context::assembled_history(&session.messages,Some(&candidate))?;
                let reduced = context::with_memories(&reduced,memories);
                let mut estimate = context::ContextUsage::default();
                estimate.set_input_budget(session.usage.input_budget());
                budget.check(&reduced)?;
                estimate.check_request(model,&reduced,tools)?;
                session.compaction = Some(candidate);
                session.usage.reset();
                checkpoint(session)?;
                continue;
            }
        };
        cancel.check()?;
        let usage = response.usage;
        match response.reply {
            ModelReply::FinalAnswer(answer) => {
                session.messages.push(Message::Assistant(answer));
                session.usage.record(usage, input_count + 1);
                on_usage(predicted, usage);
                return Ok(());
            }
            ModelReply::ToolCalls(calls) => {
                // Validate before recording or executing any call.
                let mut ids = std::collections::HashSet::new();
                if calls.is_empty() || calls.iter().any(|call|
                    call.id.is_empty() || call.name.is_empty() || !ids.insert(call.id.as_str())) {
                    return Err("Invalid tool call batch".into());
                }
                for call in &calls {
                    session.messages.push(Message::ToolCall {
                        id: call.id.clone(), name: call.name.clone(), arguments: call.arguments.clone(),
                    });
                }
                session.usage.record(usage, input_count + calls.len());
                on_usage(predicted, usage);
                checkpoint(session)?; // Persist the whole batch intent before any side effect.
                let mut fatal = None;
                for call in calls {
                    let result = if let Some(error) = &fatal {
                        Err(format!("Skipped after fatal tool error: {error}"))
                    } else {
                        match cancel.check() {
                            Err(error) => Err(error),
                            Ok(()) => match tools.iter_mut().find(|tool| tool.name == call.name) {
                                Some(tool) => match tool.execute.execute(&call.arguments) {
                                    Ok(value) => Ok(value),
                                    Err(crate::ToolError::Recoverable(error)) => Err(error),
                                    Err(crate::ToolError::Fatal(error)) => {
                                        fatal = Some(format!("{}: {error}", call.name));
                                        Err(format!("Fatal tool error: {error}"))
                                    }
                                },
                                None => Err(format!("Unknown tool: {}", call.name)),
                            },
                        }
                    };
                    // Stopped batches still get one paired result for every call.
                    session.messages.push(Message::ToolResult { id: call.id, name: call.name, result });
                    checkpoint(session)?;
                }
                cancel.check()?;
                if let Some(error) = fatal { return Err(format!("Fatal tool error: {error}")); }
            }
        }
    }

    Err("Model turn limit reached".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ModelResponse, TokenUsage};

    #[test]
    fn host_receives_usage_even_when_turn_limit_is_reached() {
        struct UsageModel;
        impl Model for UsageModel {
            fn reply(&mut self, _: &[Message], _: &[Tool]) -> Result<ModelResponse, String> {
                Ok(ModelResponse {
                    reply: ModelReply::ToolCalls(vec![crate::ToolCall { id: "1".into(), name: "missing".into(), arguments: "".into() }]),
                    usage: Some(TokenUsage { input_tokens: 20, output_tokens: 5 }),
                })
            }
        }
        let mut session = Session::new(vec![Message::User("test".into())]);
        let mut usages = Vec::new();
        assert!(run_with_usage(&mut session, &mut UsageModel, &mut [], 1, &context::ContextBudget { max_chars: 1000 }, |u| usages.push(u)).is_err());
        assert_eq!(usages, vec![Some(TokenUsage { input_tokens: 20, output_tokens: 5 })]);
    }

    #[test]
    fn records_after_assistant_before_tool_and_reuses_context_on_followup() {
        struct UsageModel;
        impl Model for UsageModel {
            fn reply(&mut self, messages: &[Message], _: &[Tool]) -> Result<ModelResponse, String> {
                let reply = if messages.len() == 1 {
                    ModelReply::ToolCalls(vec![crate::ToolCall { id: "idid".into(), name: "read".into(), arguments: "".into() }])
                } else { ModelReply::FinalAnswer("done".into()) };
                Ok(ModelResponse { reply, usage: Some(TokenUsage { input_tokens: 100, output_tokens: 10 }) })
            }
        }
        let mut session = Session::new(vec![Message::User("test".into())]);
        let mut tools = [Tool { name: "read", description: "read", execute: Box::new(|_: &str| Ok("abcdefgh".into()))}];
        let budget = context::ContextBudget { max_chars: 1000 };

        let mut predictions = Vec::new();
        run_with_context(&mut session, &mut UsageModel, &mut tools, 2, &budget, |p, _| predictions.push(p)).unwrap();
        assert_eq!(predictions, vec![3, 114]);
        session.messages.push(Message::User("next".into()));
        run_with_context(&mut session, &mut UsageModel, &mut tools, 1, &budget, |p, _| predictions.push(p)).unwrap();
        assert_eq!(predictions.last(), Some(&111));
    }

    #[test]
    fn token_overflow_stops_before_model_and_preserves_baseline_and_history() {
        struct MustNotCall;
        impl Model for MustNotCall {
            fn reply(&mut self, _: &[Message], _: &[Tool]) -> Result<ModelResponse, String> {
                panic!("Over-budget request must not reach model");
            }
        }
        let mut session = Session::new(vec![Message::User("test".into())]);

        session.usage.record(Some(TokenUsage { input_tokens: 100, output_tokens: 10 }), 1);
        session.messages.push(Message::User("next".into()));
        session.usage.set_input_budget(Some(110));
        let error = run_with_context(&mut session, &mut MustNotCall, &mut [], 1,
            &context::ContextBudget { max_chars: 1000 }, |_, _| panic!("No response callback expected")).unwrap_err();
        assert_eq!(error, "Estimated input token budget exceeded: 111 > 110");
        assert_eq!(session.messages, vec![Message::User("test".into()), Message::User("next".into())]);
        assert_eq!(session.usage.estimate(&session.messages, &mut []), 111);
        session.usage.set_input_budget(Some(111));
        assert_eq!(session.usage.check(&session.messages, &mut []).unwrap(), 111);
        session.usage.reset(); // 清除基准，不清除预算。
        session.usage.set_input_budget(Some(0));
        assert!(session.usage.check(&session.messages, &mut []).is_err());
        session.usage.set_input_budget(None);
        assert!(session.usage.check(&session.messages, &mut []).is_ok());
    }

    struct TestModel {
        tool_name: &'static str,
        expected_result: Result<String, String>,
    }

    impl Model for TestModel {
        fn reply(&mut self, messages: &[Message], tools: &[Tool]) -> Result<ModelResponse, String> {
            assert_eq!(tools.len(), 1);
            if messages.len() == 1 {
                assert_eq!(messages[0], Message::User("Inspect current page".to_owned()));
                return Ok(ModelReply::ToolCalls(vec![crate::ToolCall {
                    id: "call_1".to_owned(),
                    name: self.tool_name.to_owned(),
                    arguments: "current".to_owned(),
                }]).into());
            }
            assert_eq!(messages.len(), 3);
            assert_eq!(messages[1], Message::ToolCall {
                id: "call_1".to_owned(),
                name: self.tool_name.to_owned(), arguments: "current".to_owned(),
            });
            assert_eq!(messages[2], Message::ToolResult {
                id: "call_1".to_owned(),
                name: self.tool_name.to_owned(), result: self.expected_result.clone(),
            });
            Ok(ModelReply::FinalAnswer("Done".to_owned()).into())
        }
    }

    fn read_page(arguments: &str) -> Result<String, String> {
        assert_eq!(arguments, "current");
        Ok("Home".to_owned())
    }

    fn tool() -> Tool {
        Tool { name: "read_page", description: "Read current page", execute: Box::new(read_page)}
    }

    #[test]
    fn tool_result_returns_to_model_before_final_answer() {
        let mut model = TestModel { tool_name: "read_page", expected_result: Ok("Home".to_owned()) };
        let mut session = Session::new(vec![Message::User("Inspect current page".into())]);
        run(&mut session, &mut model, &mut [tool()], 2, &crate::context::ContextBudget { max_chars: 10000 }).unwrap();
        assert_eq!(session.messages.last(), Some(&Message::Assistant("Done".to_owned())));
    }

    #[test]
    fn unknown_tool_is_reported_to_model() {
        let mut model = TestModel {
            tool_name: "missing", expected_result: Err("Unknown tool: missing".to_owned()),
        };
        let mut session = Session::new(vec![Message::User("Inspect current page".into())]);
        assert!(run(&mut session, &mut model, &mut [tool()], 2, &crate::context::ContextBudget { max_chars: 10000 }).is_ok());
    }

    struct RecoveringModel { calls: usize }
    impl Model for RecoveringModel {
        fn reply(&mut self, messages: &[Message], _: &[Tool]) -> Result<ModelResponse, String> {
            self.calls += 1;
            let arguments = match self.calls {
                1 => "invalid",
                2 => {
                    assert!(matches!(messages.last(), Some(Message::ToolResult { id, result: Err(error), .. })
                        if id == "attempt-1" && error == "Expected current"));
                    "current"
                }
                3 => {
                    assert!(matches!(messages.last(), Some(Message::ToolResult { id, result: Ok(value), .. })
                        if id == "attempt-2" && value == "Home"));
                    return Ok(ModelReply::FinalAnswer("Recovered: Home".into()).into());
                }
                _ => panic!("Unexpected additional model call"),
            };
            Ok(ModelReply::ToolCalls(vec![crate::ToolCall {
                id: format!("attempt-{}", self.calls), name: "read_page".into(), arguments: arguments.into(),
            }]).into())
        }
    }

    #[test]
    fn model_can_correct_failed_arguments_in_sync_and_streaming_runs() {
        for streaming in [false, true] {
            let mut model = RecoveringModel { calls: 0 };
            let mut session = Session::new(vec![Message::User("Read the current page".into())]);
            let mut tools = [Tool { name:"read_page", description:"Read page",
                execute:Box::new(|arguments: &str| if arguments == "current" { Ok("Home".into()) }
                    else { Err("Expected current".into()) }) }];
            let budget = context::ContextBudget { max_chars:10000 };
            if streaming {
                run_stream(&mut session, &mut model, &mut tools, 3, &budget, |_| {}).unwrap();
            } else {
                run(&mut session, &mut model, &mut tools, 3, &budget).unwrap();
            }
            assert_eq!(model.calls, 3);
            assert_eq!(session.messages.len(), 6);
            assert_eq!(session.messages.last(), Some(&Message::Assistant("Recovered: Home".into())));
        }
    }

    #[test]
    fn repeated_tool_failures_stop_at_turn_limit_and_preserve_results() {
        struct RetryingModel { calls: usize }
        impl Model for RetryingModel {
            fn reply(&mut self, _: &[Message], _: &[Tool]) -> Result<ModelResponse, String> {
                self.calls += 1;
                Ok(ModelReply::ToolCalls(vec![crate::ToolCall {
                    id:format!("attempt-{}", self.calls), name:"read_page".into(), arguments:"current".into(),
                }]).into())
            }
        }
        let mut model = RetryingModel { calls:0 };
        let mut session = Session::new(vec![Message::User("Read page".into())]);
        let mut tools = [Tool { execute:Box::new(|_: &str| Err("Offline".into())), ..tool() }];
        let error = run(&mut session, &mut model, &mut tools, 3,
            &context::ContextBudget { max_chars:10000 }).unwrap_err();
        assert_eq!(error, "Model turn limit reached");
        assert_eq!(model.calls, 3);
        assert_eq!(session.messages.len(), 7);
        for (index, pair) in session.messages[1..].chunks_exact(2).enumerate() {
            let expected = format!("attempt-{}", index + 1);
            assert!(matches!(&pair[0], Message::ToolCall { id, .. } if id == &expected));
            assert!(matches!(&pair[1], Message::ToolResult { id, result:Err(error), .. }
                if id == &expected && error == "Offline"));
        }
    }

    #[test]
    fn fatal_tool_error_stops_batch_and_model_with_all_results_paired() {
        struct BatchModel { calls:usize }
        impl Model for BatchModel {
            fn reply(&mut self, _: &[Message], _: &[Tool]) -> Result<ModelResponse,String> {
                self.calls += 1;
                assert_eq!(self.calls,1,"Fatal error must not return to the model");
                Ok(ModelReply::ToolCalls(["success","fatal","skipped"].iter().map(|id| crate::ToolCall {
                    id:(*id).into(),name:"work".into(),arguments:(*id).into(),
                }).collect()).into())
            }
        }
        struct Worker(std::sync::Arc<std::sync::atomic::AtomicUsize>);
        impl crate::ToolHandler for Worker {
            fn execute(&mut self, args:&str) -> Result<String,crate::ToolError> {
                self.0.fetch_add(1,std::sync::atomic::Ordering::SeqCst);
                match args {
                    "success" => Ok("done".into()),
                    "fatal" => Err(crate::ToolError::Fatal("Storage corrupted".into())),
                    _ => panic!("Remaining tools must be skipped"),
                }
            }
        }
        for streaming in [false,true] {
            let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let mut tools = [Tool {name:"work",description:"work",execute:Box::new(Worker(calls.clone()))}];
            let mut model = BatchModel {calls:0};
            let mut session = Session::new(vec![Message::User("go".into())]);
            let budget = context::ContextBudget {max_chars:10000};
            let result = if streaming {
                run_stream(&mut session,&mut model,&mut tools,3,&budget,|_| {})
            } else { run(&mut session,&mut model,&mut tools,3,&budget) };
            assert_eq!(result.unwrap_err(),"Fatal tool error: work: Storage corrupted");
            assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst),2);
            assert_eq!(model.calls,1);
            assert_eq!(session.messages.len(),7);
            assert!(matches!(&session.messages[4],Message::ToolResult {id,result:Ok(text),..} if id=="success" && text=="done"));
            assert!(matches!(&session.messages[5],Message::ToolResult {id,result:Err(text),..} if id=="fatal" && text.contains("Storage corrupted")));
            assert!(matches!(&session.messages[6],Message::ToolResult {id,result:Err(text),..} if id=="skipped" && text.starts_with("Skipped after fatal")));
        }
    }

    #[test]
    fn failed_tool_is_reported_to_model() {
        let mut model = TestModel { tool_name: "read_page", expected_result: Err("Disconnected".to_owned()) };
        let failed_tool = Tool { execute: Box::new(|_: &str| Err("Disconnected".to_owned())), ..tool() };
        let mut session = Session::new(vec![Message::User("Inspect current page".into())]);
        assert!(run(&mut session, &mut model, &mut [failed_tool], 2, &crate::context::ContextBudget { max_chars: 10000 }).is_ok());
    }

    #[test]
    fn turn_limit_stops_the_loop() {
        let mut model = TestModel { tool_name: "read_page", expected_result: Ok("Home".to_owned()) };
        let mut session = Session::new(vec![Message::User("Inspect current page".into())]);
        assert_eq!(run(&mut session, &mut model, &mut [tool()], 1, &crate::context::ContextBudget { max_chars: 10000 }).unwrap_err(), "Model turn limit reached");
        assert_eq!(session.messages.len(), 3); // 已执行的工具记录不因达到上限丢失。
    }

    #[test]
    fn oversized_context_stops_before_model_call_without_deleting_history() {
        struct MustNotRun;
        impl Model for MustNotRun {
            fn reply(&mut self, _: &[Message], _: &[Tool]) -> Result<ModelResponse, String> {
                panic!("Over-budget context must not reach the model");
            }
        }
        let mut session = Session::new(vec![Message::User("你好".into())]);
        let budget = context::ContextBudget { max_chars: 1 };
        let error = run(&mut session, &mut MustNotRun, &mut [], 1, &budget).unwrap_err();
        assert_eq!(error, "Context character budget exceeded: 2 > 1");
        assert_eq!(session.messages, vec![Message::User("你好".into())]);
    }

    #[test]
    fn tool_results_are_checked_before_next_model_call_and_remain_in_history() {
        let mut session = Session::new(vec![Message::User("Inspect current page".into())]);
        let budget = context::ContextBudget { max_chars: "Inspect current page".chars().count() };
        let mut model = TestModel { tool_name: "read_page", expected_result: Ok("Home".into()) };
        let error = run(&mut session, &mut model, &mut [tool()], 2, &budget).unwrap_err();
        assert!(error.starts_with("Context character budget exceeded:"));
        assert_eq!(session.messages.len(), 3);
        assert!(matches!(&session.messages[2], Message::ToolResult { result: Ok(text), .. } if text == "Home"));
    }

    #[test]
    fn next_run_receives_previous_user_tool_and_assistant_history() {
        struct FollowUpModel;
        impl Model for FollowUpModel {
            fn reply(&mut self, messages: &[Message], _: &[Tool]) -> Result<ModelResponse, String> {
                assert_eq!(messages.len(), 5);
                assert_eq!(messages[0], Message::User("Inspect current page".into()));
                assert_eq!(messages[1], Message::ToolCall {
                    id: "call_1".into(), name: "read_page".into(), arguments: "current".into(),
                });
                assert_eq!(messages[2], Message::ToolResult {
                    id: "call_1".into(), name: "read_page".into(), result: Ok("Home".into()),
                });
                assert_eq!(messages[3], Message::Assistant("Done".into()));
                assert_eq!(messages[4], Message::User("What page did you read?".into()));
                Ok(ModelReply::FinalAnswer("Home".into()).into())
            }
        }
        let mut session = Session::new(vec![Message::User("Inspect current page".into())]);
        let mut model = TestModel { tool_name: "read_page", expected_result: Ok("Home".into()) };
        run(&mut session, &mut model, &mut [tool()], 2, &crate::context::ContextBudget { max_chars: 10000 }).unwrap();
        session.messages.push(Message::User("What page did you read?".into()));
        run(&mut session, &mut FollowUpModel, &mut [], 1, &crate::context::ContextBudget { max_chars: 10000 }).unwrap();
        assert_eq!(session.messages.len(), 6);
        assert_eq!(session.messages.last(), Some(&Message::Assistant("Home".into())));
    }
}

#[cfg(test)]
mod stream_tests {
    use super::*;
    struct StreamingModel { fail: bool }
    impl Model for StreamingModel {
        fn reply(&mut self, _: &[Message], _: &[Tool]) -> Result<crate::ModelResponse, String> {
            panic!("Must use streaming entry")
        }
        fn stream(&mut self, _: &[Message], _: &[Tool], on_text: &mut dyn FnMut(&str)) -> Result<crate::ModelResponse, String> {
            on_text("hello");
            on_text(" world");
            if self.fail { return Err("disconnected".into()); }
            Ok(crate::ModelResponse {
                reply: ModelReply::FinalAnswer("hello world".into()),
                usage: Some(crate::TokenUsage { input_tokens: 10, output_tokens: 2 }),
            })
        }
    }
    #[test]
    fn streams_deltas_and_commits_only_complete_reply() {
        let mut session = Session::new(vec![Message::User("hi".into())]);
        let budget = context::ContextBudget { max_chars: 1000 };
        let mut deltas = Vec::new();
        run_stream(&mut session, &mut StreamingModel { fail: false }, &mut [], 1, &budget, |s| deltas.push(s.to_owned())).unwrap();
        assert_eq!(deltas, ["hello", " world"]);
        assert_eq!(session.messages.last(), Some(&Message::Assistant("hello world".into())));
        assert_eq!(session.usage.estimate(&session.messages, &mut []), 12);
        let before = format!("{:?}", session.messages);
        assert!(run_stream(&mut session, &mut StreamingModel { fail: true }, &mut [], 1, &budget, |_| {}).is_err());
        assert_eq!(format!("{:?}", session.messages), before);
    }
}

#[cfg(test)]
mod batch_tests {
    use super::*;
    use crate::{ModelResponse, ToolCall, CancellationToken, CANCELLED};

    struct BatchModel { ids: Vec<&'static str>, requests: usize }
    impl Model for BatchModel {
        fn reply(&mut self, messages: &[Message], _: &[Tool]) -> Result<ModelResponse, String> {
            self.requests += 1;
            if self.requests == 1 {
                return Ok(ModelReply::ToolCalls(self.ids.iter().map(|id| ToolCall {
                    id: (*id).into(), name: "work".into(), arguments: (*id).into(),
                }).collect()).into());
            }
            assert!(matches!(&messages[1], Message::ToolCall { id, .. } if id == "a"));
            assert!(matches!(&messages[2], Message::ToolCall { id, .. } if id == "b"));
            assert!(matches!(&messages[3], Message::ToolResult { id, result: Err(_), .. } if id == "a"));
            assert!(matches!(&messages[4], Message::ToolResult { id, result: Ok(value), .. } if id == "b" && value == "b"));
            Ok(ModelReply::FinalAnswer("done".into()).into())
        }
    }
    fn session() -> Session { Session::new(vec![Message::User("go".into())]) }
    fn model(ids: Vec<&'static str>) -> BatchModel { BatchModel { ids, requests: 0 } }

    #[test]
    fn batch_results_reach_next_model_even_when_first_tool_fails() {
        let mut tools = [Tool { name: "work", description: "test", execute: Box::new(|input: &str|
            if input == "a" { Err("failed".into()) } else { Ok(input.into()) })}];
        let mut session = session();
        let mut notifications = 0;
        run_with_usage(&mut session, &mut model(vec!["a", "b"]), &mut tools, 2,
            &context::ContextBudget { max_chars: 1000 }, |_| notifications += 1).unwrap();
        assert_eq!(notifications, 2, "Usage is reported once per model response");
        assert_eq!(session.messages.last(), Some(&Message::Assistant("done".into())));
    }

    #[test]
    fn invalid_batch_is_rejected_before_recording_or_execution() {
        let mut tools = [Tool { name: "work", description: "test", execute: Box::new(|_: &str| panic!("must not execute"))}];
        for ids in [vec![], vec![""], vec!["a", "a"]] {
            let mut session = session();
            assert_eq!(run(&mut session, &mut model(ids), &mut tools, 1,
                &context::ContextBudget { max_chars: 1000 }).unwrap_err(), "Invalid tool call batch");
            assert_eq!(session.messages.len(), 1);
        }
    }

    #[test]
    fn cancellation_skips_remaining_calls_and_keeps_every_result_paired() {
        thread_local! { static SIGNAL: std::cell::RefCell<Option<CancellationToken>> = const { std::cell::RefCell::new(None) }; }
        fn execute(input: &str) -> Result<String, String> {
            assert_eq!(input, "a", "Second tool must not execute");
            SIGNAL.with(|signal| signal.borrow().as_ref().unwrap().cancel());
            Ok("completed".into())
        }
        let cancel = CancellationToken::default();
        SIGNAL.with(|signal| *signal.borrow_mut() = Some(cancel.clone()));
        let mut tools = [Tool { name: "work", description: "test", execute: Box::new(execute) }];
        let mut session = session();
        let mut model = model(vec!["a", "b"]);
        assert_eq!(run_stream_cancellable(&mut session, &mut model, &mut tools, 2,
            &context::ContextBudget { max_chars: 1000 }, &cancel, |_| {}).unwrap_err(), CANCELLED);
        assert_eq!(model.requests, 1);
        assert_eq!(session.messages.len(), 5);
        assert!(matches!(&session.messages[3], Message::ToolResult { id, result: Ok(_), .. } if id == "a"));
        assert!(matches!(&session.messages[4], Message::ToolResult { id, result: Err(error), .. } if id == "b" && error == CANCELLED));
    }
}

#[cfg(test)]
mod memory_tests {
    use super::*;
    use crate::{Memory, ModelResponse};

    struct Inspect { expected: &'static str, calls: usize }
    impl Model for Inspect {
        fn reply(&mut self, messages: &[Message], _: &[Tool]) -> Result<ModelResponse, String> {
            assert_eq!(messages[0], Message::System("mentor".into()));
            assert!(matches!(&messages[1], Message::User(text) if text.contains(self.expected)));
            assert_eq!(messages.iter().filter(|m| matches!(m, Message::User(t) if t.starts_with("Pinned memory reference"))).count(), 1);
            self.calls += 1;
            Ok(ModelReply::FinalAnswer("done".into()).into())
        }
    }

    #[test]
    fn next_run_replaces_memory_without_polluting_history() {
        let mut session = Session::new(vec![Message::System("mentor".into()), Message::User("hello".into())]);
        let mut memories = vec![Memory { id: "preference".into(), content: "short advice".into() }];
        let budget = context::ContextBudget { max_chars: 1000 };
        run_with_memories(&mut session, &mut Inspect { expected: "short advice", calls: 0 }, &mut [], 1, &budget, &memories).unwrap();
        memories[0].content = "detailed advice".into();
        session.messages.push(Message::User("again".into()));
        run_with_memories(&mut session, &mut Inspect { expected: "detailed advice", calls: 0 }, &mut [], 1, &budget, &memories).unwrap();
        assert_eq!(session.messages.len(), 5);
        assert!(!session.messages.iter().any(|m| matches!(m, Message::User(t) if t.contains("memory reference"))));
    }

    #[test]
    fn memory_is_checked_against_both_budgets_before_calling_model() {
        let mut session = Session::new(vec![Message::System("mentor".into()), Message::User("hello".into())]);
        let memories = [Memory { id: "fact".into(), content: "x".repeat(200) }];
        let mut model = Inspect { expected: "unused", calls: 0 };
        let error = run_with_memories(&mut session, &mut model, &mut [], 1,
            &context::ContextBudget { max_chars: 50 }, &memories).unwrap_err();
        assert!(error.contains("character budget"));
        session.usage.set_input_budget(Some(20));
        let error = run_with_memories(&mut session, &mut model, &mut [], 1,
            &context::ContextBudget { max_chars: 1000 }, &memories).unwrap_err();
        assert!(error.contains("token budget"));
        assert_eq!(model.calls, 0);
        assert_eq!(session.messages.len(), 2);
    }
}

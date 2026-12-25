use crate::{context, Message, Model, ModelReply, Tool, Session};

/// 继续宿主持有的对话；调用前由宿主追加用户消息。
/// max_turns 限制本次模型调用次数；成功或失败时，已有消息都留在原列表中。
/// budget 在每次模型调用前检查消息；不限制模型输出或工具结果的分配大小。
pub fn run(
    session: &mut Session,
    model: &mut impl Model,
    tools: &[Tool],
    max_turns: usize,
    budget: &context::ContextBudget,
) -> Result<(), String> {
    run_with_usage(session, model, tools, max_turns, budget, |_| {})
}

/// 每次成功收到模型回复时通知宿主；后续工具或请求失败不会撤回通知。
pub fn run_with_usage(
    session: &mut Session,
    model: &mut impl Model,
    tools: &[Tool],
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
    tools: &[Tool],
    max_turns: usize,
    budget: &context::ContextBudget,
    mut on_usage: impl FnMut(u64, Option<crate::TokenUsage>),
) -> Result<(), String> {
    run_loop(session, model, tools, max_turns, budget, &mut on_usage, None, &crate::CancellationToken::default())
}

pub fn run_stream(
    session: &mut Session, model: &mut impl Model, tools: &[Tool], max_turns: usize,
    budget: &context::ContextBudget, mut on_text: impl FnMut(&str),
) -> Result<(), String> {
    run_stream_cancellable(session, model, tools, max_turns, budget, &crate::CancellationToken::default(), &mut on_text)
}

pub fn run_stream_cancellable(
    session: &mut Session, model: &mut impl Model, tools: &[Tool], max_turns: usize,
    budget: &context::ContextBudget, cancel: &crate::CancellationToken, mut on_text: impl FnMut(&str),
) -> Result<(), String> {
    run_loop(session, model, tools, max_turns, budget, &mut |_, _| {}, Some(&mut on_text), cancel)
}

fn run_loop(
    session: &mut Session, model: &mut impl Model, tools: &[Tool], max_turns: usize,
    budget: &context::ContextBudget, on_usage: &mut dyn FnMut(u64, Option<crate::TokenUsage>),
    mut on_text: Option<&mut dyn FnMut(&str)>,
    cancel: &crate::CancellationToken,
) -> Result<(), String> {
    let Session { messages, usage: context } = session;
    for _ in 0..max_turns {
        cancel.check()?;
        let input = context::assemble(messages, tools);
        budget.check(input.messages)?;
        let predicted = context.check_request(model, input.messages, input.tools)?;
        let response = match on_text.as_deref_mut() {
            Some(callback) => model.stream_cancellable(input.messages, input.tools, cancel, callback)?,
            None => model.reply(input.messages, input.tools)?,
        };
        cancel.check()?;
        let usage = response.usage;
        match response.reply {
            ModelReply::FinalAnswer(answer) => {
                messages.push(Message::Assistant(answer));
                context.record(usage, messages.len());
                on_usage(predicted, usage);
                return Ok(());
            }
            ModelReply::CallTool { id, name, arguments } => {
                messages.push(Message::ToolCall {
                    id: id.clone(),
                    name: name.clone(),
                    arguments: arguments.clone(),
                });

                context.record(usage, messages.len());
                on_usage(predicted, usage);

                let result = match cancel.check() {
                    Err(error) => Err(error),
                    Ok(()) => match tools.iter().find(|tool| tool.name == name) {
                        Some(tool) => (tool.execute)(&arguments),
                        None => Err(format!("Unknown tool: {name}")),
                    },
                };

                // 工具失败也交回模型；核心不擅自重复执行动作。
                messages.push(Message::ToolResult { id, name, result });
                cancel.check()?;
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
                    reply: ModelReply::CallTool { id: "1".into(), name: "missing".into(), arguments: "".into() },
                    usage: Some(TokenUsage { input_tokens: 20, output_tokens: 5 }),
                })
            }
        }
        let mut session = Session::new(vec![Message::User("test".into())]);
        let mut usages = Vec::new();
        assert!(run_with_usage(&mut session, &mut UsageModel, &[], 1, &context::ContextBudget { max_chars: 1000 }, |u| usages.push(u)).is_err());
        assert_eq!(usages, vec![Some(TokenUsage { input_tokens: 20, output_tokens: 5 })]);
    }

    #[test]
    fn records_after_assistant_before_tool_and_reuses_context_on_followup() {
        struct UsageModel;
        impl Model for UsageModel {
            fn reply(&mut self, messages: &[Message], _: &[Tool]) -> Result<ModelResponse, String> {
                let reply = if messages.len() == 1 {
                    ModelReply::CallTool { id: "idid".into(), name: "read".into(), arguments: "".into() }
                } else { ModelReply::FinalAnswer("done".into()) };
                Ok(ModelResponse { reply, usage: Some(TokenUsage { input_tokens: 100, output_tokens: 10 }) })
            }
        }
        let mut session = Session::new(vec![Message::User("test".into())]);
        let tools = [Tool { name: "read", description: "read", execute: |_| Ok("abcdefgh".into()) }];
        let budget = context::ContextBudget { max_chars: 1000 };

        let mut predictions = Vec::new();
        run_with_context(&mut session, &mut UsageModel, &tools, 2, &budget, |p, _| predictions.push(p)).unwrap();
        assert_eq!(predictions, vec![3, 114]);
        session.messages.push(Message::User("next".into()));
        run_with_context(&mut session, &mut UsageModel, &tools, 1, &budget, |p, _| predictions.push(p)).unwrap();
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
        let error = run_with_context(&mut session, &mut MustNotCall, &[], 1,
            &context::ContextBudget { max_chars: 1000 }, |_, _| panic!("No response callback expected")).unwrap_err();
        assert_eq!(error, "Estimated input token budget exceeded: 111 > 110");
        assert_eq!(session.messages, vec![Message::User("test".into()), Message::User("next".into())]);
        assert_eq!(session.usage.estimate(&session.messages, &[]), 111);
        session.usage.set_input_budget(Some(111));
        assert_eq!(session.usage.check(&session.messages, &[]).unwrap(), 111);
        session.usage.reset(); // 清除基准，不清除预算。
        session.usage.set_input_budget(Some(0));
        assert!(session.usage.check(&session.messages, &[]).is_err());
        session.usage.set_input_budget(None);
        assert!(session.usage.check(&session.messages, &[]).is_ok());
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
                return Ok(ModelReply::CallTool {
                    id: "call_1".to_owned(),
                    name: self.tool_name.to_owned(),
                    arguments: "current".to_owned(),
                }.into());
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
        Tool { name: "read_page", description: "Read current page", execute: read_page }
    }

    #[test]
    fn tool_result_returns_to_model_before_final_answer() {
        let mut model = TestModel { tool_name: "read_page", expected_result: Ok("Home".to_owned()) };
        let mut session = Session::new(vec![Message::User("Inspect current page".into())]);
        run(&mut session, &mut model, &[tool()], 2, &crate::context::ContextBudget { max_chars: 10000 }).unwrap();
        assert_eq!(session.messages.last(), Some(&Message::Assistant("Done".to_owned())));
    }

    #[test]
    fn unknown_tool_is_reported_to_model() {
        let mut model = TestModel {
            tool_name: "missing", expected_result: Err("Unknown tool: missing".to_owned()),
        };
        let mut session = Session::new(vec![Message::User("Inspect current page".into())]);
        assert!(run(&mut session, &mut model, &[tool()], 2, &crate::context::ContextBudget { max_chars: 10000 }).is_ok());
    }

    #[test]
    fn failed_tool_is_reported_to_model() {
        let mut model = TestModel { tool_name: "read_page", expected_result: Err("Disconnected".to_owned()) };
        let failed_tool = Tool { execute: |_| Err("Disconnected".to_owned()), ..tool() };
        let mut session = Session::new(vec![Message::User("Inspect current page".into())]);
        assert!(run(&mut session, &mut model, &[failed_tool], 2, &crate::context::ContextBudget { max_chars: 10000 }).is_ok());
    }

    #[test]
    fn turn_limit_stops_the_loop() {
        let mut model = TestModel { tool_name: "read_page", expected_result: Ok("Home".to_owned()) };
        let mut session = Session::new(vec![Message::User("Inspect current page".into())]);
        assert_eq!(run(&mut session, &mut model, &[tool()], 1, &crate::context::ContextBudget { max_chars: 10000 }).unwrap_err(), "Model turn limit reached");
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
        let error = run(&mut session, &mut MustNotRun, &[], 1, &budget).unwrap_err();
        assert_eq!(error, "Context character budget exceeded: 2 > 1");
        assert_eq!(session.messages, vec![Message::User("你好".into())]);
    }

    #[test]
    fn tool_results_are_checked_before_next_model_call_and_remain_in_history() {
        let mut session = Session::new(vec![Message::User("Inspect current page".into())]);
        let budget = context::ContextBudget { max_chars: "Inspect current page".chars().count() };
        let mut model = TestModel { tool_name: "read_page", expected_result: Ok("Home".into()) };
        let error = run(&mut session, &mut model, &[tool()], 2, &budget).unwrap_err();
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
        run(&mut session, &mut model, &[tool()], 2, &crate::context::ContextBudget { max_chars: 10000 }).unwrap();
        session.messages.push(Message::User("What page did you read?".into()));
        run(&mut session, &mut FollowUpModel, &[], 1, &crate::context::ContextBudget { max_chars: 10000 }).unwrap();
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
        run_stream(&mut session, &mut StreamingModel { fail: false }, &[], 1, &budget, |s| deltas.push(s.to_owned())).unwrap();
        assert_eq!(deltas, ["hello", " world"]);
        assert_eq!(session.messages.last(), Some(&Message::Assistant("hello world".into())));
        assert_eq!(session.usage.estimate(&session.messages, &[]), 12);
        let before = format!("{:?}", session.messages);
        assert!(run_stream(&mut session, &mut StreamingModel { fail: true }, &[], 1, &budget, |_| {}).is_err());
        assert_eq!(format!("{:?}", session.messages), before);
    }
}

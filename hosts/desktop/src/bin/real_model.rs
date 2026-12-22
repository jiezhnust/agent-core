//! 桌面宿主：负责配置与 HTTP，复用核心循环和共享协议转换。
use agent_core::context::ContextBudget;
use agent_core::{run_with_context, Message};
use agent_desktop::{model::HttpModel, tools};
use std::env;

fn required_env(name: &str) -> Result<String, String> {
    env::var(name).ok().filter(|v| !v.trim().is_empty())
        .ok_or_else(|| format!("Set {name} before running this example"))
}

fn main() -> Result<(), String> {
    let mut model = HttpModel::new(
        required_env("MODEL_API_URL")?,
        required_env("MODEL_API_KEY")?,
        required_env("MODEL_NAME")?,
    )?;
    let limits = model.limits()?;
    let output_tokens = 4096.min(limits.max_output_tokens);
    model.set_output_tokens(output_tokens);
    let margin = limits.context_window / 10;
    let input_budget = limits.input_budget(output_tokens, margin)?;
    println!("Model capacity: window={}, max_output={}", limits.context_window, limits.max_output_tokens);
    println!("Input budget: {input_budget}, reserved_output={}, margin={margin}", output_tokens);
    let task = env::args().nth(1).unwrap_or_else(||
        "请调用 read_page 读取当前页面，input 填 current。根据工具结果告诉我页面标题和校验码，不要猜测。".to_owned());
    let tools = [tools::read_page()];
    let mut messages = vec![
        Message::System("你是设备助手。必须根据工具结果回答，不要猜测页面内容。".into()),
        Message::User(task),
    ];
    let budget = ContextBudget { max_chars: 10000 };
    let mut context = agent_core::context::ContextUsage::default();
    context.set_input_budget(Some(input_budget));
    run_with_context(&mut messages, &mut model, &tools, 4, &budget, &mut context, |predicted, usage| {
        println!("Predicted input (rough): {predicted}");
        match usage {
            Some(usage) => println!("Tokens: input={}, output={}", usage.input_tokens, usage.output_tokens),
            None => println!("Tokens: unavailable"),
        }
    })?;
    for message in &messages {
        if let Message::ToolCall { id, name, .. } = message {
            println!("Tool call: {name}, id={id}");
        }
    }
    if let Some(Message::Assistant(answer)) = messages.last() {
        println!("{answer}");
    }
    Ok(())
}

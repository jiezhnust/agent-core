//! 桌面宿主：负责配置与 HTTP，复用核心循环和共享协议转换。
use agent_core::context::ContextBudget;
use agent_core::{SessionManager, Message};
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
    let model_budget = agent_core::context::ModelBudget::new(&model, 4096, 10)?;
    model.set_output_tokens(model_budget.output_tokens);
    println!("Model capacity: window={}, max_output={}", model_budget.limits.context_window, model_budget.limits.max_output_tokens);
    println!("Input budget: {}, reserved_output={}, margin={}", model_budget.input_limit, model_budget.output_tokens, model_budget.margin);
    let task = env::args().nth(1).unwrap_or_else(||
        "请调用 read_page 读取当前页面，input 填 current。根据工具结果告诉我页面标题和校验码，不要猜测。".to_owned());
    let mut tools = [tools::read_page()];
    let mut sessions = SessionManager::default();
    let id = sessions.create_session(
        "你是设备助手。根据工具结果或会话历史回答，不要猜测页面内容。",
        Some(model_budget.input_limit),
    )?;
    let budget = ContextBudget { max_chars: 10000 };
    sessions.run_stream(id, &task, &mut model, &mut tools, 4, &budget, |text| {
        use std::io::Write;
        print!("{text}");
        let _ = std::io::stdout().flush();
    })?;
    println!();
    if let Some(Message::Assistant(answer)) = sessions.get_session(id).and_then(|s| s.messages.last()) {
        println!("First answer: {answer}");
    }
    sessions.run(id, "不要再次调用工具。根据刚才的记录，页面标题和校验码分别是什么？", &mut model, &mut tools, 4, &budget)?;
    let session = sessions.get_session(id).ok_or("Session not found")?;
    for message in &session.messages {
        if let Message::ToolCall { id, name, .. } = message {
            println!("Tool call: {name}, id={id}");
        }
    }
    if let Some(Message::Assistant(answer)) = session.messages.last() {
        println!("{answer}");
    }
    Ok(())
}

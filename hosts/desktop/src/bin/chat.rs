//! 最小交互宿主：复用同一会话，模型连接参数从环境变量读取。
use agent_core::{context::{ContextBudget, ModelBudget}, SessionManager};
use agent_desktop::model::HttpModel;
use std::{env, io::{self, Write}};

fn required(name: &str) -> Result<String, String> {
    env::var(name).ok().filter(|v| !v.trim().is_empty())
        .ok_or_else(|| format!("Missing environment variable: {name}"))
}

fn main() -> Result<(), String> {
    let mut model = HttpModel::new(required("MODEL_API_URL")?, required("MODEL_API_KEY")?, required("MODEL_NAME")?)?;
    let capacity = ModelBudget::new(&model, 4096, 10)?;
    model.set_output_tokens(capacity.output_tokens);
    let mut sessions = SessionManager::default();
    let system = "你是一个有帮助的助手。请使用用户的语言回答。";
    let mut id = sessions.create_session(system, Some(capacity.input_limit))?;
    let budget = ContextBudget { max_chars: usize::MAX };
    println!("聊天已连接。输入 /new 新建会话，/exit 退出。回答将逐段显示。");
    loop {
        print!("\n你：");
        io::stdout().flush().map_err(|_| "Failed to flush console")?;
        let mut input = String::new();
        if io::stdin().read_line(&mut input).map_err(|_| "Failed to read console")? == 0 { break; }
        let input = input.trim();
        match input {
            "/exit" => break,
            "/new" => {
                id = sessions.create_session(system, Some(capacity.input_limit))?;
                println!("已创建新会话。");
                continue;
            }
            "" => continue,
            _ => {}
        }
        print!("助手：");
        io::stdout().flush().map_err(|_| "Failed to flush console")?;
        let mut display_error = false;
        let result = sessions.run_stream(id, input, &mut model, &mut [], 4, &budget, |text| {
            print!("{text}");
            if io::stdout().flush().is_err() { display_error = true; }
        });
        println!();
        if display_error { return Err("Failed to display streaming response".into()); }
        match result {
            Ok(()) => {},
            Err(error) => eprintln!("本轮失败：{error}\n会话记录已保留；输入 /new 可重新开始。"),
        }
    }
    Ok(())
}

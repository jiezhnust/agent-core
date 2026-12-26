//! 桌面宿主提供的具体工具。当前仅为模拟页面。
use agent_core::Tool;

pub fn read_page() -> Tool {
    Tool {
        name: "read_page",
        description: "读取当前模拟页面，input 必须为 current，返回标题和校验码。",
        execute: Box::new(read_current_page),
    }
}

fn read_current_page(input: &str) -> Result<String, String> {
    println!("Executing read_page({input:?})");
    if input != "current" {
        return Err("Expected input: current".to_owned());
    }
    Ok("页面标题：首页；校验码：PAGE-7319".to_owned())
}

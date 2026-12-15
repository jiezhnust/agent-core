/// 工具说明与实现都由宿主提供。
/// 当前只支持文本参数；模型适配器负责协议包装，以后再扩展自定义参数 Schema。
pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub execute: fn(&str) -> Result<String, String>,
}


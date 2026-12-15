/// 参考 OpenCode 的文本估算：UTF-16 长度除以 4，四舍五入。
/// 使用 UTF-16 是为了与 JavaScript string.length 一致；不是 UTF-8 字节数。
/// 这不是 tokenizer，短文本可以估算为 0，中文等内容的误差可能较大。
/// 不包含角色、工具协议或多模态开销，不能作为精确的窗口限制。
pub fn estimate_tokens(text: &str) -> usize {
    let units = text.encode_utf16().count();
    units / 4 + usize::from(units % 4 >= 2)
}

#[cfg(test)]
mod tests {
    use super::estimate_tokens;

    #[test]
    fn matches_opencode_rounding_boundaries() {
        for (text, expected) in [("", 0), ("a", 0), ("ab", 1), ("abcd", 1), ("abcde", 1), ("abcdef", 2)] {
            assert_eq!(estimate_tokens(text), expected);
        }
    }

    #[test]
    fn matches_javascript_utf16_length_for_unicode() {
        assert_eq!(estimate_tokens("你好"), 1);
        assert_eq!(estimate_tokens("🦀"), 1);
        assert_eq!(estimate_tokens("🦀🦀🦀"), 2);
    }
}

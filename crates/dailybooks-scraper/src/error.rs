//! 书源模块统一错误类型。service 层可直接 `to_string()` 转成中文提示。

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ScrapeError {
    #[error("书源校验失败: {0}")]
    Validation(String),

    #[error("书源错误: {0}")]
    Rule(String),

    #[error("规则语法错误: {0}")]
    RuleSyntax(String),

    #[error("正则错误: {0}")]
    Regex(String),

    #[error("网址错误: {0}")]
    Url(String),

    #[error("请求头错误: {0}")]
    Header(String),

    #[error("书源已停用: {0}")]
    Disabled(String),

    #[error("网络请求失败: {0}")]
    Request(String),

    #[error("网络请求超时: {0}")]
    Timeout(String),

    #[error("HTTP 状态异常 {status}: {url}")]
    HttpStatus { status: u16, url: String },

    #[error("页面解析失败: {0}")]
    Parse(String),

    #[error("页面解码失败: {0}")]
    Decode(String),

    #[error("脚本执行失败: {0}")]
    Js(String),
}

impl ScrapeError {
    /// 把异常转成给用户看的中文说明（service 层可直接使用）。
    pub fn user_message(&self) -> String {
        self.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_messages_are_chinese_and_stable() {
        let e = ScrapeError::HttpStatus {
            status: 404,
            url: "https://example.com/a".into(),
        };
        assert_eq!(e.user_message(), "HTTP 状态异常 404: https://example.com/a");
        let e = ScrapeError::Disabled("s1".into());
        assert_eq!(e.user_message(), "书源已停用: s1");
    }
}

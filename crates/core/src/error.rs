use thiserror::Error;

/// Unified error type for `music2apple-core`.
#[derive(Debug, Error)]
pub enum AppError {
    #[error("网易云认证失败: {0}")]
    NetEaseAuth(String),

    #[error("网易云接口异常: {0}")]
    NetEaseApi(String),

    #[error("QQ音乐认证失败: {0}")]
    QQAuth(String),

    #[error("QQ音乐接口异常: {0}")]
    QQApi(String),

    #[error("Apple Music 认证失败: {0}")]
    AppleAuth(String),

    #[error("Apple Music 接口异常: {0}")]
    AppleApi(String),

    #[error("配置错误: {0}")]
    Config(String),

    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),

    #[error("网络请求错误: {0}")]
    Http(#[from] reqwest::Error),

    #[error("JSON 解析错误: {0}")]
    Json(#[from] serde_json::Error),
}

impl AppError {
    /// Returns true if the error is an authentication/credential failure (maps to exit code 2).
    pub fn is_auth_error(&self) -> bool {
        matches!(
            self,
            AppError::NetEaseAuth(_) | AppError::QQAuth(_) | AppError::AppleAuth(_)
        )
    }
}

pub type Result<T> = std::result::Result<T, AppError>;

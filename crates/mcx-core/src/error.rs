use std::path::PathBuf;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("读写失败：{0}")]
    Io(#[from] std::io::Error),

    #[error("网络请求失败：{0}")]
    Http(#[from] reqwest::Error),

    #[error("数据格式错误：{0}")]
    Json(#[from] serde_json::Error),

    #[error("压缩包解析失败：{0}")]
    Zip(#[from] zip::result::ZipError),

    #[error("文件校验不通过：{path} 期望 {expected}，实际 {actual}")]
    HashMismatch {
        path: PathBuf,
        expected: String,
        actual: String,
    },

    #[error("版本「{0}」不在 Mojang 版本清单里")]
    UnknownVersion(String),

    #[error("实例「{0}」不存在")]
    UnknownInstance(String),

    #[error("实例「{0}」已存在")]
    DuplicateInstance(String),

    #[error("没有可用的 Java 运行时{0}")]
    NoJava(String),

    #[error("暂不支持：{0}")]
    Unsupported(String),

    #[error("{0}")]
    Msg(String),
}

impl Error {
    pub fn msg(message: impl Into<String>) -> Self {
        Error::Msg(message.into())
    }
}

impl From<String> for Error {
    fn from(value: String) -> Self {
        Error::Msg(value)
    }
}

impl From<&str> for Error {
    fn from(value: &str) -> Self {
        Error::Msg(value.to_string())
    }
}

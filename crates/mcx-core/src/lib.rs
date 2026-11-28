pub mod auth;
pub mod config;
pub mod download;
pub mod error;
pub mod instance;
pub mod java;
pub mod launch;
pub mod loader;
pub mod mirrors;
pub mod mojang;
pub mod modpack;
pub mod modrinth;
pub mod paths;
pub mod runtime;
pub mod saves;
pub mod translate;
pub mod version;

pub use error::{Error, Result};

pub const LAUNCHER_NAME: &str = "mcx";
pub const LAUNCHER_VERSION: &str = env!("CARGO_PKG_VERSION");

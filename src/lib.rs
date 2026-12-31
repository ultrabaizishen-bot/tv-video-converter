//! TVVideoPro 核心库：参数计划、运行时管理、转码调度与进度状态。

pub mod engine;
pub mod estimate;
pub mod ffmpeg;
pub mod presets;
pub mod proc;
pub mod runtime;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub mod model;
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub mod config;
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub mod vcs;
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub mod text;
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub mod sys;
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub mod pty;
pub mod fonts;
pub mod mermaid;
#[cfg(feature = "gui")]
pub mod app;
#[cfg(feature = "gui")]
pub mod theme;
#[cfg(feature = "gui")]
pub mod window_frame;
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub mod symbols;
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub mod syntax;
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub mod wsl;
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub mod rpc_client;
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub mod headless_runner;
pub mod launcher;
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub mod workspace_io;

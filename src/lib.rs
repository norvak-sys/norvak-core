#[cfg(feature = "gui")]
extern crate self as ferrum_core;
#[cfg(feature = "gui")]
#[path = "../labs/j04/c3a.rs"]
mod c3a;
#[cfg(feature = "gui")]
#[path = "../labs/j04/c3c.rs"]
pub mod c3c;
#[cfg(feature = "gui")]
#[path = "../labs/j04/c3d.rs"]
pub mod c3d;
#[cfg(feature = "gui")]
#[path = "../labs/j04/c3e2a.rs"]
pub mod c3e2a;
#[cfg(feature = "gui")]
pub mod connection;
pub mod data;
pub mod engine;
pub mod extended;
pub mod hardware;
pub mod j04;
mod lease;
pub mod nvml;
pub mod process;
#[cfg(feature = "gui")]
#[path = "../labs/j04/projection.rs"]
#[allow(dead_code)]
mod projection;
#[cfg(feature = "gui")]
pub mod rc1;
pub mod scope;
#[cfg(feature = "gui")]
pub mod ui;
#[cfg(all(test, feature = "gui"))]
mod volatile;

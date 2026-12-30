//! Local inference driver and model providers for Clave minds.
// r[impl minds.model-rank]
pub mod catalog;
// r[impl minds.scheduler]
pub mod driver;
// r[impl minds.provider]
mod mind;
// r[impl minds.remote]
pub mod providers;
// r[impl minds.startup]
pub mod setup;
// r[impl minds.discovery]
pub mod registry;
// r[impl minds.result-budget]
pub mod reducer;

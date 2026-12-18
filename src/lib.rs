//! The loadcraft engine: interprets a Qlik load script and exports to SQL.
//! `job` is the entry point shared by the command line and the graphical interface.
mod agg;
mod date;
mod db;
mod env;
mod eval;
pub mod export;
mod expr;
mod files;
mod funcs;
mod interp;
pub mod job;
mod load;
pub mod mcp;
mod paths;
mod qvd;
mod script;
mod state;
mod stmt;
#[cfg(test)]
mod tests;
mod value;

pub use funcs::known as is_function;
pub use value::QErr;

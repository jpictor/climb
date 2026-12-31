//! One JSON object per log line on stdout, which Lambda sends to the function's log group.
//! Lines carry source hosts, paths, counts and error codes only: never account or climb
//! identifiers, positions or object keys under a user prefix.

use serde_json::Value;

pub fn line(value: Value) {
    println!("{value}");
}

/// Routes the runtime's own diagnostics to the log group as JSON.
pub fn init() {
    let _ = tracing_subscriber::fmt()
        .json()
        .with_target(false)
        .without_time()
        .try_init();
}

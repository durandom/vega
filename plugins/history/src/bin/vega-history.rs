//! Standalone target retained for native packaging and contract comparisons.
fn main() -> std::process::ExitCode {
    vega_history::run(
        env!("CARGO_BIN_NAME"),
        std::env::args_os().skip(1).collect(),
    )
}

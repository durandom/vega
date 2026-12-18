//! Standalone target retained for contract comparisons.
fn main() -> std::process::ExitCode {
    vega_service::run(
        env!("CARGO_BIN_NAME"),
        std::env::args_os().skip(1).collect(),
    )
}

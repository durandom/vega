fn main() {
    vega_build::emit();
    println!("cargo:rerun-if-changed=helper.py");
}

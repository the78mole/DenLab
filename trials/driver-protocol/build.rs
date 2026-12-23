fn main() -> Result<(), Box<dyn std::error::Error>> {
    let schema = "proto/denlab/driver/v1/driver.proto";
    println!("cargo:rerun-if-changed={schema}");
    prost_build::Config::new()
        .bytes(["."])
        .compile_fds(protox::compile([schema], ["proto"])?)?;
    Ok(())
}

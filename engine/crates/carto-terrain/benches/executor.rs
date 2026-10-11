fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let smoke = args.iter().any(|a| a == "--test");
    let size = if smoke { 128 } else { 10000 };
    use carto_terrain::executor::Backend;
    let backend = match args.iter().position(|v| v == "--backend").map(|at| {
        args.get(at + 1)
            .expect("--backend needs cpu, auto or metal")
            .as_str()
    }) {
        Some("cpu") => Backend::Cpu,
        Some("auto") => Backend::Auto,
        Some("metal") => Backend::RequireMetal,
        Some(_) => panic!("--backend needs cpu, auto or metal"),
        None if std::env::var_os("CARTO_REQUIRE_GPU").is_some_and(|v| v == "1") => {
            Backend::RequireMetal
        }
        None => Backend::Auto,
    };
    let result = carto_terrain::executor::benchmark::run(
        size,
        size,
        512,
        backend,
        256 * 1024 * 1024,
        carto_terrain::physical_memory_bytes().expect("physical RAM"),
    )
    .expect("terrain benchmark");
    println!("{}", serde_json::to_string_pretty(&result).unwrap());
}

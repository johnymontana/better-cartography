//! Installs DuckDB's spatial and httpfs extensions into the per-user
//! directory (`~/.duckdb/extensions/<version>/<platform>/`) for development
//! builds and CI (#340):
//!
//! ```sh
//! cargo run -p carto-data --example duckdb_extensions   # or: make duckdb-extensions
//! ```
//!
//! This is the one place a development checkout downloads httpfs, from
//! extensions.duckdb.org, as an explicit step. `ProviderConnection::open`
//! only loads it and refuses with this remedy when it is missing, so an
//! acquisition never contacts a host its plan does not disclose. The
//! packaged app loads the bundled, signed copy instead and never installs.

fn main() {
    let conn = duckdb::Connection::open_in_memory().expect("an in-memory DuckDB");
    for extension in ["spatial", "httpfs"] {
        match conn.execute_batch(&format!("INSTALL {extension}; LOAD {extension};")) {
            Ok(()) => println!("installed {extension}"),
            Err(e) => {
                eprintln!("could not install the DuckDB {extension} extension: {e}");
                std::process::exit(1);
            }
        }
    }
}

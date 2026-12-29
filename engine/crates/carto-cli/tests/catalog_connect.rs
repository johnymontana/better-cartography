//! `carto catalog connect|connections|disconnect` and a keyed plan and add
//! through the real binary (#338), with the credential file in a temporary
//! config directory and the fixture pack on a loopback fault server.
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use carto_testkit::catalog::redact::{REDACTED, assert_absent};
use carto_testkit::catalog::server::{Fault, FaultServer, Resource};

const SECRET: &str = "cli-key-338-7d2e90b1";
const KEYED: &str = "/keyed/vector/places-v1.geojson";

fn carto(config: &Path, env_secret: Option<&str>, stdin: Option<&str>, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_carto"));
    command
        .env("CARTO_JOB_JOURNAL_DIR", "")
        .env("CARTO_CONFIG_DIR", config)
        .env_remove("CARTO_CATALOG_SECRET")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(secret) = env_secret {
        command.env("CARTO_CATALOG_SECRET", secret);
    }
    let mut child = command.spawn().unwrap();
    {
        let mut pipe = child.stdin.take().unwrap();
        if let Some(text) = stdin {
            pipe.write_all(text.as_bytes()).unwrap();
        }
    }
    child.wait_with_output().unwrap()
}

fn ok_lines(output: &Output) -> Vec<String> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout.clone())
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn all_text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn catalog_cli_connect_reads_env_and_plans_with_profile() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    let server = FaultServer::start();
    server.register_secret(SECRET);
    server.script(
        KEYED,
        vec![Fault::RequireBearer {
            token: SECRET.into(),
            then: Box::new(Fault::Ok(Resource::new(
                carto_testkit::catalog::fixtures::read("vector/places-v1.geojson"),
                "\"v1\"",
                "application/geo+json",
            ))),
        }],
    );
    let base = server.base_url();
    let package = dir.path().join("m.bcarto");
    let p = package.to_str().unwrap();
    let mut s = carto_session::Session::new("Keyed");
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(carto_session::Bbox::new(10.0, 50.0, 10.1, 50.08))
        .unwrap();
    s.save_package(&package).unwrap();
    let plan_args = [
        "catalog",
        "plan",
        p,
        "fixture.places_keyed",
        "--fixture-base-url",
        &base,
    ];

    // Not connected: the plan names what is needed and is blocked.
    let out = ok_lines(&carto(&config, None, None, &plan_args));
    assert!(
        out.iter().any(|l| l
            == "credentials required: a fixture connection profile (carto catalog connect fixture)"),
        "{out:?}"
    );
    assert!(
        out.last()
            .unwrap()
            .starts_with("acquirable no: credential missing")
    );
    let refused = carto(
        &config,
        None,
        None,
        &[
            "catalog",
            "add",
            p,
            "fixture.places_keyed",
            "--fixture-base-url",
            &base,
        ],
    );
    assert!(!refused.status.success());
    assert!(server.requests().is_empty());

    // No key given: refused, nothing stored. Never an argument.
    let missing = carto(&config, None, None, &["catalog", "connect", "fixture"]);
    assert!(!missing.status.success());
    assert!(all_text(&missing).contains("CARTO_CATALOG_SECRET"));
    assert!(!config.exists());
    let bad = carto(
        &config,
        Some("two\nlines"),
        None,
        &["catalog", "connect", "fixture"],
    );
    assert!(!bad.status.success());

    // Connect from the environment: the file is 0600 in a 0700 directory.
    let connected = carto(
        &config,
        Some(SECRET),
        None,
        &["catalog", "connect", "fixture"],
    );
    assert_absent(&all_text(&connected), &[SECRET]);
    let out = ok_lines(&connected);
    assert_eq!(out[0], "connected fixture (fixture) · key hidden");
    let file = config.join("catalog-credentials.json");
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&file), 0o600);
    assert_eq!(mode(&config), 0o700);

    // A second profile from standard input.
    let out = ok_lines(&carto(
        &config,
        None,
        Some("stdin-key-338\n"),
        &[
            "catalog",
            "connect",
            "fixture",
            "--profile",
            "fixture-two",
            "--stdin",
        ],
    ));
    assert_eq!(out[0], "connected fixture-two (fixture) · key hidden");

    // Connections: names only.
    let listed = carto(&config, None, None, &["catalog", "connections"]);
    assert_absent(&all_text(&listed), &[SECRET, "stdin-key-338"]);
    let out = ok_lines(&listed);
    assert_eq!(out[..2], ["fixture  fixture", "fixture-two  fixture"]);
    let json = ok_lines(&carto(
        &config,
        None,
        None,
        &["catalog", "connections", "--json"],
    ));
    assert_eq!(
        json,
        [
            r#"{"profiles":[{"profile_id":"fixture","provider_profile":"fixture"},{"profile_id":"fixture-two","provider_profile":"fixture"}]}"#
        ]
    );

    // The plan names the profile (the one named after the provider profile
    // first), the key hidden; --profile picks another.
    let planned = carto(&config, None, None, &plan_args);
    assert_absent(&all_text(&planned), &[SECRET]);
    let out = ok_lines(&planned);
    assert!(
        out.iter()
            .any(|l| l == "credentials profile fixture · key hidden"),
        "{out:?}"
    );
    assert!(out.last().unwrap().starts_with("acquirable yes"), "{out:?}");
    let mut chosen = plan_args.to_vec();
    chosen.extend(["--profile", "fixture-two", "--json"]);
    let out = ok_lines(&carto(&config, None, None, &chosen));
    let plan: serde_json::Value = serde_json::from_str(&out[0]).unwrap();
    assert_eq!(
        plan["credential"],
        serde_json::json!({"kind":"profile","profile_id":"fixture-two"})
    );
    assert_eq!(plan["rights"]["printing"], "allowed");
    assert_eq!(plan["connection_scope"]["cost"], "no_charge");
    assert!(server.requests().is_empty(), "planning sent nothing");
    let check = carto(
        &config,
        None,
        None,
        &[
            "catalog",
            "connections",
            "--test",
            "fixture",
            "--fixture-base-url",
            &base,
        ],
    );
    assert_absent(&all_text(&check), &[SECRET]);
    assert!(ok_lines(&check)[0].contains("verified"));

    // Add: the key reaches the fixture host (redacted in its log), the
    // layer is added and the saved package holds no key.
    let added = carto(
        &config,
        None,
        None,
        &[
            "catalog",
            "add",
            p,
            "fixture.places_keyed",
            "--fixture-base-url",
            &base,
        ],
    );
    assert_absent(&all_text(&added), &[SECRET]);
    let out = ok_lines(&added);
    assert!(out.last().unwrap().starts_with("added "), "{out:?}");
    assert!(
        server
            .requests()
            .iter()
            .all(|r| r.headers.get("authorization").map(String::as_str) == Some(REDACTED))
    );
    let project = std::fs::read_to_string(package.join("project.json")).unwrap();
    assert!(project.contains("Fixture Places (keyed)"));
    assert_absent(&project, &[SECRET]);

    // A file others can read is refused, with how to fix it.
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    let loose = carto(&config, None, None, &plan_args);
    assert!(!loose.status.success());
    assert!(
        all_text(&loose).contains("chmod 600"),
        "{}",
        all_text(&loose)
    );
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();

    // Disconnect: gone from the list; the plan is blocked again once the
    // last fixture profile goes.
    let out = ok_lines(&carto(
        &config,
        None,
        None,
        &["catalog", "disconnect", "--profile", "fixture"],
    ));
    assert_eq!(out, ["disconnected fixture"]);
    assert!(
        !carto(
            &config,
            None,
            None,
            &["catalog", "disconnect", "--profile", "fixture"]
        )
        .status
        .success()
    );
    ok_lines(&carto(
        &config,
        None,
        None,
        &["catalog", "disconnect", "--profile", "fixture-two"],
    ));
    let out = ok_lines(&carto(&config, None, None, &["catalog", "connections"]));
    assert_eq!(out[0], "no connections");
    let out = ok_lines(&carto(&config, None, None, &plan_args));
    assert!(
        out.last()
            .unwrap()
            .starts_with("acquirable no: credential missing")
    );
    assert_absent(&std::fs::read_to_string(&file).unwrap(), &[SECRET]);
}

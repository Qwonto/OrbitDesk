//! Compiled by tests/provider_smoke.py as both codex and claude. Offline only.
use std::io::{self, Read};
use std::path::Path;
use std::time::{Duration, Instant};
use std::{env, fs, process, thread};

fn main() {
    let path = env::current_exe().unwrap();
    let name = path.file_stem().unwrap().to_str().unwrap();
    let args: Vec<_> = env::args().skip(1).collect();
    if args == ["--version"] {
        // Only a directory created by this automated test can contain us.
        let dir = path.parent().unwrap();
        assert_eq!(
            fs::canonicalize(env::current_dir().unwrap()).unwrap(),
            fs::canonicalize(dir).unwrap()
        );
        for key in [
            "ORBIT_FIXTURE_DATA",
            "OPENAI_API_KEY",
            "ANTHROPIC_API_KEY",
            "NODE_OPTIONS",
        ] {
            assert!(env::var_os(key).is_none());
        }
        let mut input = Vec::new();
        io::stdin().read_to_end(&mut input).unwrap();
        assert!(input.is_empty());
        fs::write(
            dir.join(format!("version-{name}")),
            process::id().to_string(),
        )
        .unwrap();
        match fs::read_to_string(dir.join("version-mode"))
            .unwrap_or_default()
            .as_str()
        {
            "slow" => {
                thread::sleep(Duration::from_secs(8));
                fs::write(dir.join("should-not-exist"), "1").unwrap();
            }
            "overflow" => println!("{}", "z".repeat(8192)),
            "error" => {
                eprintln!("PRIVATE_VERSION_MARKER");
                process::exit(19);
            }
            "unknown" => println!("PRIVATE_VERSION_MARKER"),
            _ if name == "codex" => println!("codex-cli 0.123.4"),
            _ => eprintln!("2.3.456 (Claude Code)"),
        }
        return;
    }
    let pair = |flag: &str, value: &str| args.windows(2).any(|p| p == [flag, value]);
    let has = |flag: &str| args.iter().any(|a| a == flag);
    assert!(!args.iter().any(|a| a.contains("INPUT_SENTINEL")));
    assert_eq!(fs::read_to_string("marker.txt").unwrap(), "Test project");
    match name {
        "codex" => {
            assert_eq!(args[0], "exec");
            assert!(has("--ephemeral"));
            assert!(pair("--sandbox", "read-only"));
            assert!(has("--ignore-user-config"));
            assert!(pair("-c", r#"approval_policy="never""#));
            assert!(pair("-c", r#"web_search="disabled""#));
            assert_eq!(args.last().unwrap(), "-");
        }
        "claude" => {
            assert!(has("--print") && has("--no-session-persistence"));
            assert!(pair("--tools", "Read,Glob,Grep,Skill"));
            assert!(pair("--permission-mode", "dontAsk"));
            assert!(has("--strict-mcp-config") && pair("--output-format", "json"));
            assert!(pair("--disallowedTools", "mcp__*"));
            assert!(pair("--setting-sources", "user"));
            assert!(pair("--max-turns", "16"));
        }
        _ => panic!("Fixture filename mismatch"),
    }

    let mut prompt = String::new();
    io::stdin().read_to_string(&mut prompt).unwrap();
    if env::var_os("ORBIT_FIXTURE_UI").is_some() {
        assert!(prompt.contains("Orbit Desk"));
    } else {
        assert!(prompt.contains("INPUT_SENTINEL Живое стекло & | $ /"));
    }
    assert!(!prompt.contains("Private skill body"));
    if !prompt.contains("\nSYNTHESIS.") {
        assert!(prompt.contains("ui-example"));
    }
    let scratch = env::var_os("ORBIT_FIXTURE_DATA").unwrap();
    let model = args.windows(2).find(|a| a[0] == "--model").unwrap()[1].as_str();
    let marker = |suffix: &str| Path::new(&scratch).join(format!("{name}-{model}-{suffix}"));
    let hold = |stage: &str| {
        fs::write(marker(stage), process::id().to_string()).unwrap();
        thread::sleep(Duration::from_secs(8));
        fs::write(marker("should-not-exist"), "1").unwrap();
        process::exit(1)
    };
    fs::write(marker("invoked"), "1").unwrap();
    if pair("--model", "fixture-fail") {
        eprintln!("Not logged in - PRIVATE_DIAGNOSTIC_MARKER");
        process::exit(1);
    }
    let secret = format!("sk-{}", "x".repeat(40));
    let result = if model == "fixture-secret" {
        secret.as_str()
    } else if prompt.contains("\nPLAN.") {
        if model == "fixture-stop" {
            hold("planner");
        }
        // Fill a pipe with diagnostics: code that reads stdout first would block.
        eprintln!("{}", "event\n".repeat(32_768));
        r#"{"tasks":[{"title":"Alpha","task":"Scan UI"},{"title":"Beta","task":"Scan tests"}]}"#
    } else if prompt.contains("\nWORKER.") {
        let alpha = prompt.contains("Alpha");
        let (me, peer) = if alpha { ("A", "B") } else { ("B", "A") };
        // Neither worker can finish until its peer also started.
        fs::write(marker(me), "1").unwrap();
        let start = Instant::now();
        while !marker(peer).exists() {
            assert!(start.elapsed() < Duration::from_secs(8), "Not parallel");
            thread::sleep(Duration::from_millis(15));
        }
        if matches!(model, "fixture-both" | "fixture-quit")
            || (model == "fixture-partial" && !alpha)
        {
            hold(&format!("worker-{me}"));
        }
        if alpha {
            "UI_OK"
        } else {
            "TESTS_OK"
        }
    } else {
        assert!(
            prompt.contains("\nSYNTHESIS.")
                && prompt.contains("UI_OK")
                && prompt.contains("TESTS_OK")
        );
        if model == "fixture-synthesis" {
            hold("summary");
        }
        "Итог: оба ответа получены."
    };
    if name == "claude" {
        // Tests only emit one-line strings without control bytes.
        let escaped = result.replace('\\', r#"\\"#).replace('"', r#"\""#);
        println!(
            r#"{{"type":"result","subtype":"success","result":"{}","is_error":false}}"#,
            escaped
        );
    } else {
        println!("{result}");
    }
}

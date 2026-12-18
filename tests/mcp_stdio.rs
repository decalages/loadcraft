//! The MCP server as a process: which requests get a reply when the input closes.
use std::io::Write;
use std::process::{Command, Stdio};

const ENDLESS: &str = "DO WHILE 1=1\\n LET a = 1;\\nLOOP";

fn run_script(script: &str) -> String {
    format!(r#"{{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{{"name":"run_script","arguments":{{"script":"{script}"}}}}}}"#)
}

/// Sends the lines, closes the input at once and returns the server's output.
fn talk(lines: &[String]) -> String {
    let root = tempfile::tempdir().unwrap();
    let mut server = Command::new(env!("CARGO_BIN_EXE_loadcraft"))
        .args(["mcp", "--root"])
        .arg(root.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut input = server.stdin.take().unwrap();
    for l in lines {
        writeln!(input, "{l}").unwrap();
    }
    drop(input);
    let out = server.wait_with_output().unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn short_run_replies_after_input_closes() {
    let out = talk(&[run_script("T: LOAD 1 AS a AUTOGENERATE 3;")]);
    assert!(out.contains(r#""id":7"#) && out.contains(r#""isError":false"#) && out.contains("3 row(s)"), "{out}");
}

#[test]
fn long_run_is_stopped_with_a_reply() {
    let out = talk(&[run_script(ENDLESS)]);
    assert!(out.contains(r#""id":7"#) && out.contains(r#""isError":true"#) && out.contains("Run cancelled"), "{out}");
}

#[test]
fn run_cancelled_by_the_client_gets_no_reply() {
    let cancel = r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":7}}"#;
    let out = talk(&[run_script(ENDLESS), cancel.to_string()]);
    assert_eq!(out, "");
}

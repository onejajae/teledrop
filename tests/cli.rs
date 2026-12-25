use std::io::Write;
use std::process::{Command, Stdio};
const BIN: &str = env!("CARGO_BIN_EXE_teledrop");

#[test]
fn command_works_before_loading_server_configuration() {
    let output = Command::new(BIN)
        .args(["hash-password", "--help"])
        .env_remove("WEB_PASSWORD")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("--stdin")
    );
    for (args, input, code) in [
        (vec!["hash-password"], "", 2),
        (vec!["hash-password", "--stdin"], "   \n", 1),
        (vec!["hash-password", "mistyped"], "", 2),
    ] {
        let mut child = Command::new(BIN)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(code));
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
}
#[test]
fn stdin_reads_only_one_line_and_preserves_spaces() {
    use argon2::{Argon2, PasswordHash, PasswordVerifier};
    let mut child = Command::new(BIN)
        .args(["hash-password", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(" test 비밀 \r\nignored\n".as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    let text = String::from_utf8(result.stdout).unwrap();
    assert!(text.starts_with("$argon2id$v=19$m=65536,t=3,p=4$"));
    let hash = PasswordHash::new(text.trim()).unwrap();
    assert!(
        Argon2::default()
            .verify_password(" test 비밀 ".as_bytes(), &hash)
            .is_ok()
    );
}

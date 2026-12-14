use std::io::Cursor;

use serde_json::Value;

use super::*;

const BODY: &str = "Untrusted 📬 Matrix message\nwith a newline.";
const SENDER: &str = "@trusted:example.org";
const ROOM: &str = "!room:example.org";

#[test]
fn encrypted_entries_use_independent_capabilities_and_expire() {
    let dir = tempfile::tempdir().unwrap();
    let first = store_at(dir.path(), BODY, SENDER, ROOM, 100).unwrap();
    let second = store_at(dir.path(), BODY, SENDER, ROOM, 100).unwrap();
    assert!(valid_reference(&first));
    assert_ne!(first, second);
    let path = entry_path(dir.path(), &first);
    assert!(!path.file_name().unwrap().to_string_lossy().contains(&first));
    let bytes = fs::read(&path).unwrap();
    for secret in [BODY, SENDER, ROOM, &first] {
        assert!(
            !bytes
                .windows(secret.len())
                .any(|window| window == secret.as_bytes())
        );
    }
    let recovered: Value =
        serde_json::from_str(&read_message(dir.path(), &first, 100 + TTL - 1).unwrap()).unwrap();
    assert_eq!(recovered["body"], BODY);
    assert_eq!(recovered["sender"], SENDER);
    assert_eq!(recovered["room"], ROOM);
    assert!(
        recovered["trust"]
            .as_str()
            .unwrap()
            .starts_with("Untrusted")
    );
    assert!(read_message(dir.path(), &first, 100 + TTL).is_none());
    assert!(read_message(dir.path(), &"a".repeat(64), 100).is_none());
    assert!(read_message(dir.path(), "../entry", 100).is_none());
}

#[test]
fn ciphertext_expiration_and_reference_swap_tampering_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let first = store_at(dir.path(), BODY, SENDER, ROOM, 100).unwrap();
    let second = store_at(dir.path(), "other", SENDER, ROOM, 100).unwrap();
    let path = entry_path(dir.path(), &first);
    let original = fs::read(&path).unwrap();
    let mut tampered = original.clone();
    tampered[HEADER_LENGTH] ^= 1;
    fs::write(&path, tampered).unwrap();
    assert!(read_message(dir.path(), &first, 100).is_none());

    let mut tampered = original.clone();
    tampered[..EXPIRY_LENGTH].copy_from_slice(&(100 + 2 * TTL).to_le_bytes());
    fs::write(&path, tampered).unwrap();
    assert!(read_message(dir.path(), &first, 100 + TTL).is_none());

    fs::write(entry_path(dir.path(), &second), original).unwrap();
    assert!(read_message(dir.path(), &second, 100).is_none());
}

#[test]
fn logout_purges_inbox_entries_and_incomplete_writes() {
    let dir = tempfile::tempdir().unwrap();
    let reference = store(dir.path(), BODY, SENDER, ROOM).unwrap();
    let pending = dir.path().join(format!("{PENDING_PREFIX}ab"));
    let other = dir.path().join("unrelated");
    fs::write(&pending, "interrupted ciphertext").unwrap();
    fs::write(&other, "unrelated app data").unwrap();
    purge(dir.path()).unwrap();
    purge(dir.path()).unwrap();
    assert!(!pending.exists());
    assert!(!entry_path(dir.path(), &reference).exists());
    assert!(other.exists());
}

#[test]
fn stdio_handshake_discovers_one_tool_and_reads_only_by_reference() {
    let dir = tempfile::tempdir().unwrap();
    let reference = store(dir.path(), BODY, SENDER, ROOM).unwrap();
    let requests = [
        json!({"jsonrpc":"2.0","id":0,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"fake","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"parley_read","arguments":{"reference":reference}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"parley_read","arguments":{"reference":"../secret"}}}),
        json!({"jsonrpc":"2.0","id":5,"method":"resources/list"}),
        json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"parley_write","arguments":{"body":"test"}}}),
    ];
    let stdin = requests
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    let mut stdout = Vec::new();
    mcp::serve(dir.path(), Cursor::new(stdin), &mut stdout).unwrap();
    let replies: Vec<Value> = String::from_utf8(stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 7);
    assert_eq!(replies[0]["error"]["code"], -32002);
    assert_eq!(replies[1]["result"]["protocolVersion"], "2025-06-18");
    let tools = replies[2]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "parley_read");
    assert_eq!(tools[0]["annotations"]["readOnlyHint"], true);
    let text = replies[3]["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(serde_json::from_str::<Value>(text).unwrap()["body"], BODY);
    assert_eq!(replies[4]["result"]["isError"], true);
    assert_eq!(replies[5]["error"]["code"], -32601);
    assert_eq!(replies[6]["error"]["code"], -32602);
}
